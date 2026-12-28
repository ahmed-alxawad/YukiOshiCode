export * as CredentialVault from "./vault.js"

/**
 * Keeps sign-in secrets in the OS keychain. The credential table stays the index; its `value` column
 * holds a reference when the keychain confirmed the secret, and the plain value otherwise, so a missing
 * or refusing keychain never loses a sign-in.
 *
 * It also brings over the sign-ins of 0.4.2, which live in the keychain and not in auth.json.
 */
import { randomUUID } from "node:crypto"
import { existsSync } from "node:fs"
import { readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { eq } from "drizzle-orm"
import { Cause, Effect, Option, Schema } from "effect"
import type { Credential } from "@yukioshi/schema/credential"
import type { EffectFlock } from "@yukioshi/util/effect-flock"
import { warnSecretOutsideProfile } from "@yukioshi/util/win-private"
import { replaceFile } from "@yukioshi/util/atomic-replace"
import type { Database } from "../database/database.js"
import { importLegacyEntries, legacyCredential } from "../database/migration/20260805200742_import_legacy_credentials.js"
import { KVTable } from "../kv/sql.js"
import { ErrorSummary } from "../util/error-summary.js"
import type { KeychainStore } from "./keychain.js"
import { CredentialTable } from "./sql.js"

/** Account under which 0.4.2 kept all sign-ins as one JSON object. */
const legacyAccount = "credentials"
const stateKey = "credential:keychain"

type Stored = (typeof CredentialTable.$inferSelect)["value"]
type State = { imported?: boolean; removed?: string[] }

const decodeJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))

export function parseObject(text: string | undefined): Record<string, unknown> | undefined {
  if (!text) return
  const value = Option.getOrUndefined(decodeJson(text))
  if (typeof value !== "object" || value === null || Array.isArray(value)) return
  return value as Record<string, unknown>
}

const trimID = (id: string) => id.replace(/\/+$/, "")

const reference = (value: unknown) => {
  if (typeof value !== "object" || value === null) return
  const input = value as { type?: unknown; ref?: unknown }
  return input.type === "keychain" && typeof input.ref === "string" ? input.ref : undefined
}

export function make(input: {
  /** Undefined when the keychain is switched off. */
  readonly keychain: KeychainStore | undefined
  readonly db: Database.Interface["db"]
  readonly flock: EffectFlock.Interface
  /** Data folder that holds the 0.4.2 auth.json. */
  readonly data: string
}) {
  const { keychain, db } = input
  const authFile = path.join(input.data, "auth.json")
  const cache = new Map<string, string>()

  // A keychain helper that fails counts as "no answer"; its output is never logged.
  const attempt = <A>(run: () => Promise<A>) => Effect.promise(() => run().catch(() => undefined))
  const available = keychain
    ? attempt(() => keychain.isAvailable()).pipe(Effect.map((value) => value === true))
    : Effect.succeed(false)
  const read = (account: string) => attempt(async () => keychain?.get(account))
  const forget = (account: string) => attempt(async () => keychain?.delete(account))
  /** True only when reading the entry back returns exactly what was written. */
  const write = (account: string, text: string) =>
    attempt(async () => {
      if (!keychain) return false
      await keychain.set(account, text)
      return (await keychain.get(account)) === text
    }).pipe(Effect.map((value) => value === true))

  const seal = (id: string, value: Credential.Value) =>
    Effect.gen(function* () {
      // External credentials hold no secret.
      if (value.type === "external" || !(yield* available)) return value as Stored
      const ref = `credential:${id}:${randomUUID()}`
      const text = JSON.stringify(value)
      if (!(yield* write(ref, text))) {
        yield* forget(ref)
        yield* Effect.logWarning("keychain refused a credential, kept in the database", { credentialID: id })
        return value as Stored
      }
      cache.set(ref, text)
      return { type: "keychain", ref } as unknown as Stored
    })

  /** The secret value of a stored column, or undefined while the keychain cannot give it. */
  const open = (stored: Stored) =>
    Effect.gen(function* () {
      const ref = reference(stored)
      if (!ref) return stored
      const text = cache.get(ref) ?? (yield* read(ref))
      const value = parseObject(text)
      if (!text || !value) {
        yield* Effect.logWarning("keychain entry of a credential cannot be read", { account: ref })
        return
      }
      cache.set(ref, text)
      return value as unknown as Stored
    })

  const drop = (stored: Stored | undefined) =>
    Effect.gen(function* () {
      const ref = reference(stored)
      if (!ref) return
      cache.delete(ref)
      yield* forget(ref)
    })

  const state = db
    .select()
    .from(KVTable)
    .where(eq(KVTable.key, stateKey))
    .get()
    .pipe(
      Effect.orDie,
      Effect.map((row) => (row?.value ?? {}) as State),
    )

  const saveState = (value: State) =>
    db
      .insert(KVTable)
      .values({ key: stateKey, value })
      .onConflictDoUpdate({ target: KVTable.key, set: { value } })
      .run()
      .pipe(Effect.orDie)

  const readAuthFile = attempt(() => readFile(authFile, "utf8")).pipe(Effect.map(parseObject))

  /**
   * Runs until it has read the 0.4.2 keychain entry once. An absent entry and a locked keychain look the
   * same, so neither is remembered as done.
   */
  const importLegacy = Effect.gen(function* () {
    const current = yield* state
    if (current.imported) return
    const legacy = parseObject(yield* read(legacyAccount))
    if (!legacy) return
    const entries = Object.fromEntries(
      Object.entries(legacy).filter(([id]) => !current.removed?.includes(trimID(id))),
    )
    // Only fills integrations without a row. Where auth.json differs from the keychain it is the newer one, as
    // 0.4.2 wrote there when the keychain refused.
    yield* db.transaction((tx) => importLegacyEntries(tx, entries))
    yield* saveState({ ...current, imported: true })
  })

  /** Moves plain rows into the keychain. A row that changed meanwhile is left as it is. */
  const movePlain = Effect.gen(function* () {
    for (const row of yield* db.select().from(CredentialTable).all().pipe(Effect.orDie)) {
      if (reference(row.value) || row.value.type === "external") continue
      const sealed = yield* seal(row.id, row.value)
      if (!reference(sealed)) continue
      const moved = yield* db.transaction((tx) =>
        Effect.gen(function* () {
          const latest = yield* tx.select().from(CredentialTable).where(eq(CredentialTable.id, row.id)).get()
          if (!latest || JSON.stringify(latest.value) !== JSON.stringify(row.value)) return false
          yield* tx.update(CredentialTable).set({ value: sealed }).where(eq(CredentialTable.id, row.id)).run()
          return true
        }),
      )
      if (!moved) yield* drop(sealed)
    }
  })

  const guarded = <E, R>(message: string, effect: Effect.Effect<void, E, R>) =>
    effect.pipe(
      input.flock.withLock("credential-keychain"),
      Effect.catchCause((cause) => Effect.logWarning(message, { errors: ErrorSummary.from(Cause.squash(cause)) })),
      Effect.uninterruptible,
    )

  const prepare = keychain
    ? guarded(
        "keychain preparation failed",
        Effect.gen(function* () {
          if (!(yield* available)) return
          yield* importLegacy
          yield* movePlain
        }),
      )
    : Effect.void

  const without = (entries: Record<string, unknown>, id: string) =>
    Object.fromEntries(Object.entries(entries).filter(([key]) => trimID(key) !== id))

  const removeFromAuthFile = (id: string) =>
    Effect.gen(function* () {
      const file = yield* readAuthFile
      if (!file || Object.keys(without(file, id)).length === Object.keys(file).length) return
      yield* Effect.promise(async () => {
        const temporary = `${authFile}.${randomUUID()}`
        warnSecretOutsideProfile(authFile)
        await writeFile(temporary, JSON.stringify(without(file, id), null, 2), { mode: 0o600 })
        await replaceFile(temporary, authFile)
      })
    })

  /**
   * After a new value is saved, the auth.json copy of that integration is spent. It goes away, as in 0.4.2,
   * so that {@link fromAuthFile} never brings an old token back.
   */
  const replaced = (integrationID: string) =>
    Effect.suspend(() =>
      // Also with the keychain switched off: it may be on again later.
      keychain || existsSync(authFile)
        ? guarded("removing the old copy of a sign-in failed", removeFromAuthFile(trimID(integrationID)))
        : Effect.void,
    )

  /** The 0.4.2 file copy of a sign-in, for a start at which the keychain cannot be reached. */
  const fromAuthFile = (integrationID: string) =>
    readAuthFile.pipe(
      Effect.map((file) => {
        const id = trimID(integrationID)
        const entry = Object.entries(file ?? {}).find(([key]) => trimID(key) === id)
        const value = entry ? legacyCredential(id, entry[1]) : undefined
        // The same shape as a stored column: JSON leaves out the absent fields the row decoder rejects.
        return value ? (JSON.parse(JSON.stringify(value)) as Stored) : undefined
      }),
    )

  /**
   * Signing out of an integration also removes the copies 0.4.2 left behind, and records it so that a
   * later import cannot bring the sign-in back.
   */
  const signedOut = (integrationID: string) =>
    guarded(
      "removing the old copy of a sign-in failed",
      Effect.gen(function* () {
        const current = yield* state
        const id = trimID(integrationID)
        yield* saveState({ ...current, removed: [...new Set([...(current.removed ?? []), id])] })
        if (yield* available) {
          // Rewritten only once everything in it is stored here too, so that a bad write loses nothing.
          const legacy = current.imported ? parseObject(yield* read(legacyAccount)) : undefined
          if (legacy && Object.keys(without(legacy, id)).length !== Object.keys(legacy).length)
            yield* write(legacyAccount, JSON.stringify(without(legacy, id)))
          yield* forget(id)
        }
        yield* removeFromAuthFile(id)
      }),
    )

  return { seal, open, drop, prepare, replaced, fromAuthFile, signedOut }
}
