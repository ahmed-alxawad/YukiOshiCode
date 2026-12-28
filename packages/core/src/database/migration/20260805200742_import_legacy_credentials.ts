import { readFile } from "node:fs/promises"
import path from "node:path"
import { sql } from "drizzle-orm"
import { Effect, Option, Schema } from "effect"
import { Credential } from "@yukioshi/schema/credential"
import { Integration } from "@yukioshi/schema/integration"
import { NonNegativeInt } from "@yukioshi/schema/schema"
import { Global } from "@yukioshi/util/global"
import type { DatabaseMigration } from "../migration.js"

const LegacyOAuth = Schema.Struct({
  type: Schema.Literal("oauth"),
  refresh: Schema.String,
  access: Schema.String,
  expires: NonNegativeInt,
  accountId: Schema.optional(Schema.String),
  enterpriseUrl: Schema.optional(Schema.String),
})
const LegacyKey = Schema.Struct({
  type: Schema.Literal("api"),
  key: Schema.String,
  metadata: Schema.optional(Schema.Record(Schema.String, Schema.String)),
})
const LegacyWellKnown = Schema.Struct({
  type: Schema.Literal("wellknown"),
  key: Schema.String,
  token: Schema.String,
})
const LegacyValue = Schema.Union([LegacyOAuth, LegacyKey, LegacyWellKnown])
const decodeJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))
const decodeValue = Schema.decodeUnknownOption(LegacyValue)
const wellKnownSourcesKey = "wellknown:sources"

const migration: DatabaseMigration.Imperative = {
  id: "20260805200742_import_legacy_credentials",
  up(tx) {
    return Effect.gen(function* () {
      const global = yield* Global.Service
      return yield* importLegacyCredentials(tx, path.join(global.data, "auth.json"))
    })
  },
}

export default migration

export function importLegacyCredentials(tx: Parameters<DatabaseMigration.Imperative["up"]>[0], filepath: string) {
  return Effect.gen(function* () {
    const content = yield* Effect.promise(() => readFile(filepath, "utf8").catch(() => undefined))
    if (content === undefined) return
    const input = Option.getOrUndefined(decodeJson(content))
    if (typeof input !== "object" || input === null || Array.isArray(input)) {
      return yield* Effect.logWarning("Skipped legacy credential file that is not a JSON object", { path: filepath })
    }
    return yield* importLegacyEntries(tx, input)
  })
}

/** Converts one sign-in of the old format, or returns undefined when it is not one. */
export function legacyCredential(integrationID: string, raw: unknown): Credential.Value | undefined {
  const value = Option.getOrUndefined(decodeValue(raw))
  if (!value || !integrationID) return
  if (value.type === "api") return Credential.Key.make({ type: "key", key: value.key, metadata: value.metadata })
  if (value.type === "wellknown") return Credential.Key.make({ type: "key", key: value.token })
  return Credential.OAuth.make({
    type: "oauth",
    methodID: Integration.MethodID.make(methodID(integrationID)),
    refresh: value.refresh,
    access: value.access,
    expires: value.expires,
    metadata:
      value.accountId || value.enterpriseUrl
        ? {
            ...(value.accountId ? { accountID: value.accountId } : {}),
            ...(value.enterpriseUrl ? { enterpriseUrl: value.enterpriseUrl } : {}),
          }
        : undefined,
  })
}

/** Adds the sign-ins of the old format for integrations that have none yet. */
export function importLegacyEntries(tx: Parameters<DatabaseMigration.Imperative["up"]>[0], input: object) {
  return Effect.gen(function* () {
    const origins: string[] = []
    for (const [id, raw] of Object.entries(input)) {
      const integrationID = id.replace(/\/+$/, "")
      const credential = legacyCredential(integrationID, raw)
      if (!credential) continue
      if ((raw as { type?: unknown }).type === "wellknown") origins.push(integrationID)
      if (yield* tx.get(sql`SELECT id FROM credential WHERE integration_id = ${integrationID}`)) continue

      const label = credential.type === "oauth" ? "OAuth" : "API key"
      const now = Date.now()
      yield* tx.run(sql`
        INSERT INTO credential (id, integration_id, label, value, time_created, time_updated)
        VALUES (${Credential.ID.create()}, ${integrationID}, ${label}, ${JSON.stringify(credential)}, ${now}, ${now})
      `)
    }

    if (!origins.length) return
    const stored = yield* tx.get<{ value: string }>(sql`SELECT value FROM kv WHERE key = ${wellKnownSourcesKey}`)
    const decoded = stored ? Option.getOrUndefined(decodeJson(stored.value)) : undefined
    const current = Array.isArray(decoded) ? decoded.filter((item): item is string => typeof item === "string") : []
    const value = JSON.stringify(Array.from(new Set([...current, ...origins])))
    const now = Date.now()
    yield* tx.run(sql`
      INSERT INTO kv (key, value, time_created, time_updated)
      VALUES (${wellKnownSourcesKey}, ${value}, ${now}, ${now})
      ON CONFLICT (key) DO UPDATE SET value = excluded.value, time_updated = excluded.time_updated
    `)
  })
}

function methodID(integrationID: string) {
  if (integrationID === "openai") return "chatgpt-browser"
  if (["github-copilot", "opencode", "xai"].includes(integrationID)) return "device"
  return "oauth"
}
