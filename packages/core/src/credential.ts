export * as Credential from "./credential.js"

import { asc, desc, eq, type SQL } from "drizzle-orm"
import { Cause, Clock, Context, Duration, Effect, Fiber, Layer, Schema } from "effect"
import { Credential } from "@yukioshi/schema/credential"
import { CredentialLegacy } from "@yukioshi/schema/credential-legacy"
import { Integration } from "@yukioshi/schema/integration"
import { Database } from "./database/database.js"
import { Bus } from "./bus.js"
import { makeGlobalNode } from "@yukioshi/util/effect/app-node"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { CredentialTable } from "./credential/sql.js"
import { createKeychainStore, type KeychainStore } from "./credential/keychain.js"
import { CredentialVault } from "./credential/vault.js"
import { legacyCredential } from "./database/migration/20260805200742_import_legacy_credentials.js"
import { Global } from "@yukioshi/util/global"
import { join } from "node:path"
import { ErrorSummary } from "./util/error-summary.js"

export const ID = Credential.ID
export type ID = Credential.ID

export const OAuth = Credential.OAuth
export type OAuth = Credential.OAuth

export const Key = Credential.Key
export type Key = Credential.Key

export const External = Credential.External
export type External = Credential.External

export const Value = Credential.Value
export type Value = Credential.Value

export const Event = Credential.Event

/** Whether an access token is due for a refresh. `expires` 0 means the issuer gave no lifetime. */
export const expiring = (value: OAuth, now: number, margin: Duration.Input = Duration.minutes(5)) =>
  value.expires !== 0 && value.expires <= now + Duration.toMillis(margin)

/**
 * The credential a refused refresh leaves: still selected, so no other account takes over, but unusable until a new
 * sign-in replaces it.
 */
export const invalidated = (credential: OAuth): OAuth => ({
  ...credential,
  access: "",
  refresh: "",
  expires: 0,
  metadata: { ...credential.metadata, rejected: true },
})

/** Whether a refused refresh left this credential unusable; see {@link invalidated}. */
export const isInvalidated = (value: Value) => value.type === "oauth" && value.metadata?.rejected === true

export class Info extends Schema.Class<Info>("Credential.Info")({
  id: ID,
  integrationID: Integration.ID,
  label: Schema.String,
  value: Value,
}) {}

export interface Interface {
  /** Returns every stored credential. */
  readonly all: () => Effect.Effect<Info[]>
  /** Returns stored credentials belonging to one integration. */
  readonly list: (integrationID: Integration.ID) => Effect.Effect<Info[]>
  /** Returns one stored credential by ID. */
  readonly get: (id: ID) => Effect.Effect<Info | undefined>
  /**
   * Refreshes a stored OAuth credential and saves the result. Every process and Location sharing the database
   * refreshes a credential one at a time, and concurrent callers share the running refresh, including its
   * failure. The row is read again under the lock: if `stale` is false, another caller already refreshed it and
   * that row is returned. If the row changes while `refresh` runs, the stored row wins. Resolves undefined when
   * the credential is gone.
   */
  readonly refresh: (
    id: ID,
    input: {
      readonly stale: (current: OAuth, now: number) => boolean
      readonly refresh: (current: OAuth) => Effect.Effect<OAuth, unknown>
    },
  ) => Effect.Effect<OAuth | undefined, unknown>
  /**
   * Creates a credential for an integration and returns the new record. The new credential becomes the
   * integration's selection unless `activate` is false and the integration already has a credential.
   */
  readonly create: (input: {
    readonly id?: ID
    readonly integrationID: Integration.ID
    readonly value: Value
    readonly label?: string
    readonly activate?: boolean
  }) => Effect.Effect<Info>
  /** Selects a stored credential for its integration. */
  readonly activate: (id: ID) => Effect.Effect<void>
  /** Updates the label or secret value of a stored credential. */
  readonly update: (id: ID, updates: Partial<Pick<Info, "label" | "value">>) => Effect.Effect<void>
  /** Removes a stored credential. */
  readonly remove: (id: ID) => Effect.Effect<void>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Credential") {}

/**
 * Sign-ins handed to the process as `YUKIOSHI_AUTH_CONTENT`, in the format of auth.json. They replace the store
 * for reading and are never written to it or to the keychain. Invalid content is ignored.
 */
const environment = () => {
  const entries = CredentialVault.parseObject(process.env.YUKIOSHI_AUTH_CONTENT)
  if (!entries) return
  return new Map(
    Object.entries(entries).flatMap(([key, raw]) => {
      const integrationID = key.replace(/\/+$/, "")
      const value = legacyCredential(integrationID, raw)
      if (!value) return []
      const id = ID.make(`cred_env_${integrationID}`)
      const info = new Info({
        id,
        integrationID: Integration.ID.make(integrationID),
        label: value.type === "oauth" ? "OAuth" : "API key",
        value,
      })
      return [[id, info] as const]
    }),
  )
}

/** The keychain of this computer, unless it is switched off. Test runs have their own home folder. */
const systemKeychain = (data: string) => {
  const off = ["1", "true"].includes(process.env.YUKIOSHI_DISABLE_KEYCHAIN ?? "")
  if (off || process.env.YUKIOSHI_TEST_HOME) return
  return createKeychainStore({ secretsDir: join(data, "secrets") })
}

const makeLayer = (keychain?: KeychainStore) => Layer.effect(
  Service,
  Effect.gen(function* () {
    const global = yield* Global.Service
    const db = (yield* Database.Service).db
    const bus = yield* Bus.Service
    const flock = yield* EffectFlock.Service
    const scope = yield* Effect.scope
    const pending = new Map<ID, Fiber.Fiber<OAuth | undefined, unknown>>()
    const vault = CredentialVault.make({
      keychain: keychain ?? systemKeychain(global.data),
      db,
      flock,
      data: global.data,
    })
    const env = environment()
    const prepare = env ? Effect.void : yield* Effect.cached(vault.prepare)
    // Rows written before v2.1 may carry the old key credential shape.
    const decode = Schema.decodeUnknownSync(CredentialLegacy.Value)
    const stored = (row: typeof CredentialTable.$inferSelect) => {
      if (!row.integration_id) return
      return new Info({
        id: row.id,
        integrationID: row.integration_id,
        label: row.label,
        value: decode(row.value),
      })
    }
    const resolve = (row: typeof CredentialTable.$inferSelect) =>
      Effect.gen(function* () {
        const value = (yield* vault.open(row.value)) ?? (yield* recover(row))
        return value ? stored({ ...row, value }) : undefined
      })
    // A value that cannot be read was either replaced since the row was selected, or the keychain is out of reach.
    const recover = (row: typeof CredentialTable.$inferSelect) =>
      Effect.gen(function* () {
        const latest = yield* db
          .select()
          .from(CredentialTable)
          .where(eq(CredentialTable.id, row.id))
          .get()
          .pipe(Effect.orDie)
        if (!latest?.integration_id) return
        if (JSON.stringify(latest.value) !== JSON.stringify(row.value)) {
          const value = yield* vault.open(latest.value)
          if (value) return value
        }
        const rows = yield* db
          .select({ id: CredentialTable.id })
          .from(CredentialTable)
          .where(eq(CredentialTable.integration_id, latest.integration_id))
          .all()
          .pipe(Effect.orDie)
        return rows.length === 1 ? yield* vault.fromAuthFile(latest.integration_id) : undefined
      })
    const rows = (where?: SQL) =>
      prepare.pipe(
        Effect.andThen(
          db
            .select()
            .from(CredentialTable)
            .where(where)
            .orderBy(asc(CredentialTable.active), asc(CredentialTable.time_created), asc(CredentialTable.id))
            .all()
            .pipe(Effect.orDie),
        ),
        Effect.flatMap((found) => Effect.forEach(found, resolve)),
        Effect.map((found) => found.filter((credential) => credential !== undefined)),
      )
    type Transaction = Parameters<Parameters<typeof db.transaction>[0]>[0]
    const currentActive = (tx: Transaction, integrationID: Integration.ID) =>
      tx
        .select({ id: CredentialTable.id, active: CredentialTable.active })
        .from(CredentialTable)
        .where(eq(CredentialTable.integration_id, integrationID))
        .orderBy(desc(CredentialTable.active), desc(CredentialTable.time_created), desc(CredentialTable.id))
        .get()
    const deactivateAll = (tx: Transaction, integrationID: Integration.ID) =>
      tx.update(CredentialTable).set({ active: false }).where(eq(CredentialTable.integration_id, integrationID)).run()
    const switchActive = (tx: Transaction, integrationID: Integration.ID, id: ID) =>
      Effect.gen(function* () {
        yield* deactivateAll(tx, integrationID)
        yield* tx.update(CredentialTable).set({ active: true }).where(eq(CredentialTable.id, id)).run()
      })
    const logFailure =
      (message: string, fields: Record<string, unknown>) =>
      <A, E, R>(effect: Effect.Effect<A, E, R>) =>
        effect.pipe(
          Effect.onError((cause) =>
            Effect.logError(message, { ...fields, errors: ErrorSummary.from(Cause.squash(cause)) }),
          ),
          Effect.orDie,
        )

    const lock = (id: ID, operation: Effect.Effect<OAuth | undefined, unknown>) =>
      Effect.uninterruptibleMask((restore) =>
        Effect.gen(function* () {
          const current = pending.get(id)
          if (current) return yield* restore(Fiber.join(current))
          // The global scope owns the operation, not the first Session or Location waiting for it.
          // The file lock extends this to other processes sharing the database.
          const fiber = yield* operation.pipe(
            flock.withLock(`credential-refresh:${id}`),
            Effect.ensuring(Effect.sync(() => pending.delete(id))),
            Effect.forkIn(scope),
          )
          pending.set(id, fiber)
          return yield* restore(Fiber.join(fiber))
        }),
      )

    const service: Interface = Service.of({
      refresh: Effect.fn("Credential.refresh")((id, input) =>
        lock(
          id,
          Effect.gen(function* () {
            const current = yield* service.get(id)
            if (current?.value.type !== "oauth") return undefined
            if (!input.stale(current.value, yield* Clock.currentTimeMillis)) {
              yield* Effect.logInfo("credential refresh skipped", { credentialID: id, reason: "already_refreshed" })
              return current.value
            }
            const value = yield* input.refresh(current.value).pipe(Effect.timeout("30 seconds"))
            const latest = yield* service.get(id)
            if (latest?.value.type !== "oauth") return undefined
            if (latest.value.access !== current.value.access || latest.value.refresh !== current.value.refresh) {
              yield* Effect.logWarning("credential refresh discarded", {
                credentialID: id,
                reason: "changed_meanwhile",
              })
              return latest.value
            }
            yield* service.update(id, { value })
            // A routine renewal changes nothing clients show, but one that leaves no token, such as a refresh the
            // issuer refused, turns the connection into one that needs a new sign-in.
            if (!value.access && !value.refresh && (current.value.access || current.value.refresh))
              yield* bus.publish(
                Event.Updated,
                { integrationID: current.integrationID, credentialID: id },
                { global: true },
              )
            return value
          }),
        ),
      ),
      all: () => (env ? Effect.sync(() => [...env.values()]) : rows()),
      list: Effect.fn("Credential.list")((integrationID) =>
        env
          ? Effect.sync(() => [...env.values()].filter((item) => item.integrationID === integrationID))
          : rows(eq(CredentialTable.integration_id, integrationID)),
      ),
      get: Effect.fn("Credential.get")(function* (id) {
        if (env) return env.get(id)
        yield* prepare
        const row = yield* db.select().from(CredentialTable).where(eq(CredentialTable.id, id)).get().pipe(Effect.orDie)
        return row ? yield* resolve(row) : undefined
      }),
      create: Effect.fn("Credential.create")(function* (input) {
        const credential = new Info({
          id: input.id ?? ID.create(),
          integrationID: input.integrationID,
          label: input.label ?? "default",
          value: input.value,
        })
        yield* prepare
        // A new token exists only in memory until it is saved, so an interrupt waits for that.
        const activated = yield* Effect.gen(function* () {
          const sealed = yield* vault.seal(credential.id, credential.value)
          const activated = yield* db
            .transaction((tx) =>
              Effect.gen(function* () {
                const current = yield* currentActive(tx, credential.integrationID)
                const activate = input.activate !== false || !current
                if (activate) yield* deactivateAll(tx, credential.integrationID)
                // Legacy rows have no active flag and the newest one is selected, so pin it before inserting a newer row.
                if (!activate && current && !current.active)
                  yield* tx.update(CredentialTable).set({ active: true }).where(eq(CredentialTable.id, current.id)).run()
                yield* tx
                  .insert(CredentialTable)
                  .values({
                    id: credential.id,
                    integration_id: credential.integrationID,
                    label: credential.label,
                    value: sealed,
                    active: activate,
                  })
                  .run()
                return activate
              }),
            )
            .pipe(
              Effect.onError(() => vault.drop(sealed)),
              logFailure("credential create failed", {
                credentialID: credential.id,
                integrationID: credential.integrationID,
              }),
            )
          yield* vault.replaced(credential.integrationID)
          return activated
        }).pipe(Effect.uninterruptible)
        yield* Effect.logInfo("credential created", {
          credentialID: credential.id,
          integrationID: credential.integrationID,
          type: credential.value.type,
          active: activated,
        })
        yield* bus.publish(
          Event.Updated,
          { integrationID: credential.integrationID, credentialID: credential.id },
          { global: true },
        )
        if (activated)
          yield* bus.publish(
            Event.Switched,
            { integrationID: credential.integrationID, credentialID: credential.id },
            { global: true },
          )
        return credential
      }),
      activate: Effect.fn("Credential.activate")(function* (id) {
        yield* prepare
        const integrationID = yield* db
          .transaction((tx) =>
            Effect.gen(function* () {
              const credential = yield* tx.select().from(CredentialTable).where(eq(CredentialTable.id, id)).get()
              if (!credential?.integration_id) return
              const active = yield* currentActive(tx, credential.integration_id)
              if (active?.id === id) return
              yield* switchActive(tx, credential.integration_id, id)
              return credential.integration_id
            }),
          )
          .pipe(logFailure("credential activate failed", { credentialID: id }))
        if (integrationID) {
          yield* Effect.logInfo("credential activated", { integrationID, credentialID: id })
          yield* bus.publish(Event.Switched, { integrationID, credentialID: id }, { global: true })
        }
      }),
      update: Effect.fn("Credential.update")(function* (id, updates) {
        if (updates.label === undefined && updates.value === undefined) return
        const fromEnv = env?.get(id)
        if (env && fromEnv) {
          // A renewed token has to last for this process, or the next request would use the spent one.
          env.set(
            id,
            new Info({ ...fromEnv, label: updates.label ?? fromEnv.label, value: updates.value ?? fromEnv.value }),
          )
          return
        }
        yield* prepare
        const credential = yield* db
          .select({
            integrationID: CredentialTable.integration_id,
            label: CredentialTable.label,
            value: CredentialTable.value,
          })
          .from(CredentialTable)
          .where(eq(CredentialTable.id, id))
          .get()
          .pipe(logFailure("credential update lookup failed", { credentialID: id }))
        if (!credential?.integrationID) {
          yield* Effect.logWarning("credential update skipped", { credentialID: id, reason: "credential_missing" })
          return
        }
        if (updates.label === credential.label && updates.value === undefined) return
        const updated = yield* Effect.gen(function* () {
          const sealed = updates.value === undefined ? undefined : yield* vault.seal(id, updates.value)
          const updated = yield* db
            .update(CredentialTable)
            .set({ label: updates.label, value: sealed })
            .where(eq(CredentialTable.id, id))
            .returning({ id: CredentialTable.id })
            .get()
            .pipe(
              Effect.onError(() => vault.drop(sealed)),
              logFailure("credential update failed", { credentialID: id, integrationID: credential.integrationID }),
            )
          yield* vault.drop(updated ? (sealed === undefined ? undefined : credential.value) : sealed)
          if (updated && sealed !== undefined) yield* vault.replaced(credential.integrationID!)
          return updated
        }).pipe(Effect.uninterruptible)
        if (!updated) {
          yield* Effect.logWarning("credential update skipped", { credentialID: id, reason: "credential_removed" })
          return
        }
        yield* Effect.logInfo("credential updated", {
          credentialID: id,
          integrationID: credential.integrationID,
          valueChanged: updates.value !== undefined,
          labelChanged: updates.label !== undefined && updates.label !== credential.label,
        })
        if (updates.label !== undefined && updates.label !== credential.label)
          yield* bus.publish(
            Event.Updated,
            { integrationID: credential.integrationID, credentialID: id },
            { global: true },
          )
      }),
      remove: Effect.fn("Credential.remove")(function* (id) {
        if (env?.delete(id)) return
        yield* prepare
        const removed = yield* db
          .transaction((tx) =>
            Effect.gen(function* () {
              const credential = yield* tx.select().from(CredentialTable).where(eq(CredentialTable.id, id)).get()
              if (!credential) return
              const active = credential.integration_id ? yield* currentActive(tx, credential.integration_id) : undefined
              yield* tx.delete(CredentialTable).where(eq(CredentialTable.id, id)).run()
              if (!credential.integration_id || active?.id !== id)
                return { switched: false as const, integrationID: credential.integration_id, value: credential.value }
              const replacement = yield* tx
                .select({ id: CredentialTable.id })
                .from(CredentialTable)
                .where(eq(CredentialTable.integration_id, credential.integration_id))
                .orderBy(desc(CredentialTable.time_created), desc(CredentialTable.id))
                .get()
              if (replacement) yield* switchActive(tx, credential.integration_id, replacement.id)
              return {
                switched: true as const,
                integrationID: credential.integration_id,
                credentialID: replacement?.id ?? null,
                value: credential.value,
              }
            }),
          )
          .pipe(logFailure("credential remove failed", { credentialID: id }))
        if (!removed) return
        yield* vault.drop(removed.value)
        if (removed.integrationID && !(removed.switched && removed.credentialID)) {
          const left = yield* db
            .select({ id: CredentialTable.id })
            .from(CredentialTable)
            .where(eq(CredentialTable.integration_id, removed.integrationID))
            .get()
            .pipe(Effect.orDie)
          if (!left) yield* vault.signedOut(removed.integrationID)
        }
        yield* Effect.logInfo("credential removed", {
          credentialID: id,
          integrationID: removed.integrationID,
          active: removed.switched,
          ...(removed.switched ? { replacementID: removed.credentialID } : {}),
        })
        if (removed.integrationID)
          yield* bus.publish(
            Event.Updated,
            { integrationID: removed.integrationID, credentialID: id },
            { global: true },
          )
        if (removed.switched)
          yield* bus.publish(
            Event.Switched,
            { integrationID: removed.integrationID, credentialID: removed.credentialID },
            { global: true },
          )
      }),
    })
    return service
  }),
)

export const makeNode = (keychain?: KeychainStore) =>
  makeGlobalNode({
    service: Service,
    layer: makeLayer(keychain),
    deps: [Database.node, Bus.node, EffectFlock.node, Global.node],
  })

export const node = makeNode()
