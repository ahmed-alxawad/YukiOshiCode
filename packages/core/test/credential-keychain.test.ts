import { describe, expect } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { Effect, Layer } from "effect"
import { Bus } from "@yukioshi/core/bus"
import { Credential } from "@yukioshi/core/credential"
import { InMemoryKeychainStore } from "@yukioshi/core/credential/keychain"
import { CredentialTable } from "@yukioshi/core/credential/sql"
import { Database } from "@yukioshi/core/database/database"
import { Integration } from "@yukioshi/core/integration"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { testEffect } from "./lib/effect"

/** Stand-in for the OS keychain; the real one is never touched. */
class StandIn extends InMemoryKeychainStore {
  mode: "works" | "missing" | "refuses" | "truncates" = "works"
  /** Writes left before the keychain stops taking any, as when it is locked halfway. */
  writes = Number.POSITIVE_INFINITY
  override isAvailable() {
    return Promise.resolve(this.mode !== "missing")
  }
  override get(key: string) {
    return this.mode === "missing" || this.mode === "refuses" ? Promise.resolve(undefined) : super.get(key)
  }
  override set(key: string, value: string) {
    if (this.mode === "missing" || this.mode === "refuses" || this.writes-- <= 0)
      return Promise.reject(new Error("refused"))
    return super.set(key, this.mode === "truncates" ? value.slice(0, 5) : value)
  }
}

const openai = Integration.ID.make("openai")
const key = (value: string) => Credential.Key.make({ type: "key", key: value })
const old = (value: string) => ({ openai: { type: "api", key: value } })

const it = testEffect(LayerNode.compile(LayerNode.group([Database.node, Bus.node, Global.node])))

/** A fresh Credential service over the same database, as after a restart of the program. */
const start = <A, E>(store: StandIn | undefined, use: (credentials: Credential.Interface) => Effect.Effect<A, E>) =>
  Effect.gen(function* () {
    const database = yield* Database.Service
    const bus = yield* Bus.Service
    const global = yield* Global.Service
    return yield* Effect.gen(function* () {
      return yield* use(yield* Credential.Service)
    }).pipe(
      Effect.provide(
        LayerNode.compile(Credential.makeNode(store), {
          replacements: [
          Database.node.replace(Layer.succeed(Database.Service, database)),
          Bus.node.replace(Layer.succeed(Bus.Service, bus)),
          Global.node.replace(Layer.succeed(Global.Service, global)),
          ],
        }),
      ),
    )
  })

const secrets = (credentials: Credential.Interface) =>
  credentials.all().pipe(Effect.map((all) => all.map((item) => (item.value.type === "key" ? item.value.key : "oauth"))))

const columns = Effect.gen(function* () {
  const db = (yield* Database.Service).db
  return JSON.stringify((yield* db.select().from(CredentialTable).all()).map((row) => row.value))
})

const authFile = Effect.gen(function* () {
  const global = yield* Global.Service
  const file = path.join(global.data, "auth.json")
  yield* Effect.promise(() => fs.mkdir(global.data, { recursive: true }))
  yield* Effect.addFinalizer(() => Effect.promise(() => fs.rm(file, { force: true })))
  return file
})

const signedInBefore = (entries: unknown) =>
  Effect.gen(function* () {
    const store = new StandIn()
    yield* Effect.promise(() => store.set("credentials", JSON.stringify(entries)))
    return store
  })

describe("Credential keychain", () => {
  it.live("keeps a 0.4.2 keychain user signed in", () =>
    Effect.gen(function* () {
      const store = yield* signedInBefore(old("from-keychain"))
      expect(yield* start(store, secrets)).toEqual(["from-keychain"])
      expect(yield* columns).not.toContain("from-keychain")
    }),
  )

  it.live("imports at a later start when the keychain refused at first", () =>
    Effect.gen(function* () {
      const store = yield* signedInBefore(old("locked"))
      store.mode = "refuses"
      expect(yield* start(store, secrets)).toEqual([])
      store.mode = "works"
      expect(yield* start(store, secrets)).toEqual(["locked"])
    }),
  )

  for (const mode of ["missing", "refuses", "truncates"] as const)
    it.live(`keeps the secret in the database when the keychain ${mode}`, () =>
      Effect.gen(function* () {
        const store = new StandIn()
        store.mode = mode
        yield* start(store, (credentials) => credentials.create({ integrationID: openai, value: key("plain") }))
        expect(yield* start(store, secrets)).toEqual(["plain"])
        expect(yield* columns).toContain("plain")
      }),
    )

  it.live("moves plain rows into the keychain and does not lose a later value it refuses", () =>
    Effect.gen(function* () {
      const store = new StandIn()
      store.mode = "missing"
      const created = yield* start(store, (credentials) =>
        credentials.create({ integrationID: openai, value: key("first") }),
      )
      store.mode = "works"
      expect(yield* start(store, secrets)).toEqual(["first"])
      expect(yield* columns).not.toContain("first")
      yield* start(store, (credentials) =>
        Effect.gen(function* () {
          yield* credentials.all()
          store.mode = "refuses"
          yield* credentials.update(created.id, { value: key("second") })
        }),
      )
      expect(yield* start(store, secrets)).toEqual(["second"])
    }),
  )

  it.live("keeps the newer auth.json value that 0.4.2 wrote when the keychain refused", () =>
    Effect.gen(function* () {
      const file = yield* authFile
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(old("newer"))))
      const store = yield* signedInBefore(old("older"))
      store.mode = "missing"
      yield* start(store, (credentials) => credentials.create({ integrationID: openai, value: key("newer") }))
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(old("newer"))))
      store.mode = "works"
      expect(yield* start(store, secrets)).toEqual(["newer"])
    }),
  )

  it.live("stays signed in from auth.json when the keychain is gone at a later start", () =>
    Effect.gen(function* () {
      const file = yield* authFile
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(old("on-file"))))
      const store = new StandIn()
      store.mode = "missing"
      const created = yield* start(store, (credentials) =>
        credentials.create({ integrationID: openai, value: key("on-file") }),
      )
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(old("on-file"))))
      store.mode = "works"
      yield* start(store, secrets)
      expect(yield* columns).not.toContain("on-file")
      store.mode = "missing"
      expect(yield* start(store, secrets)).toEqual(["on-file"])
      store.mode = "works"
      yield* start(store, (credentials) => credentials.update(created.id, { value: key("renewed") }))
      store.mode = "missing"
      expect(yield* start(store, secrets)).toEqual([])
      store.mode = "works"
      expect(yield* start(store, secrets)).toEqual(["renewed"])
    }),
  )

  it.live("loses no sign-in when the move into the keychain stops halfway", () =>
    Effect.gen(function* () {
      const store = new StandIn()
      store.mode = "missing"
      yield* start(store, (credentials) =>
        Effect.gen(function* () {
          yield* credentials.create({ integrationID: openai, value: key("one") })
          yield* credentials.create({ integrationID: Integration.ID.make("anthropic"), value: key("two") })
        }),
      )
      store.mode = "works"
      store.writes = 1
      expect((yield* start(store, secrets)).toSorted()).toEqual(["one", "two"])
      expect([(yield* columns).includes("one"), (yield* columns).includes("two")].filter(Boolean)).toHaveLength(1)
      store.writes = Number.POSITIVE_INFINITY
      expect((yield* start(store, secrets)).toSorted()).toEqual(["one", "two"])
      expect(yield* columns).not.toContain('"key"')
    }),
  )

  it.live("never brings back a token that was renewed while the keychain was switched off", () =>
    Effect.gen(function* () {
      const file = yield* authFile
      const entries = { openai: { type: "oauth", access: "spent", refresh: "spent-refresh", expires: 0 } }
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(entries)))
      const store = yield* signedInBefore(entries)
      const access = (credentials: Credential.Interface) =>
        credentials
          .all()
          .pipe(Effect.map((all) => all.map((item) => (item.value.type === "oauth" ? item.value.access : "key"))))
      expect(yield* start(store, access)).toEqual(["spent"])
      yield* start(undefined, (credentials) =>
        Effect.gen(function* () {
          const [found] = yield* credentials.list(openai)
          if (found?.value.type !== "oauth") return
          yield* credentials.update(found.id, { value: Credential.OAuth.make({ ...found.value, access: "renewed" }) })
        }),
      )
      expect(yield* start(store, access)).toEqual(["renewed"])
      store.mode = "missing"
      expect(yield* start(store, access)).toEqual([])
      store.mode = "works"
      expect(yield* start(store, access)).toEqual(["renewed"])
    }),
  )

  it.live("does not replace a sign-in made after the update", () =>
    Effect.gen(function* () {
      const store = yield* signedInBefore(old("before"))
      store.mode = "missing"
      yield* start(store, (credentials) => credentials.create({ integrationID: openai, value: key("after") }))
      store.mode = "works"
      expect(yield* start(store, secrets)).toEqual(["after"])
    }),
  )

  it.live("signing out removes the old copies and nothing comes back", () =>
    Effect.gen(function* () {
      const file = yield* authFile
      const entries = { ...old("gone"), anthropic: { type: "api", key: "stays" } }
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify(entries)))
      const store = yield* signedInBefore(entries)
      yield* start(store, (credentials) =>
        Effect.gen(function* () {
          const [found] = yield* credentials.list(openai)
          yield* credentials.remove(found!.id)
        }),
      )
      expect(yield* start(store, secrets)).toEqual(["stays"])
      expect(yield* Effect.promise(() => store.get("credentials"))).not.toContain("gone")
      expect(yield* Effect.promise(() => fs.readFile(file, "utf8"))).not.toContain("gone")
    }),
  )

  const environment = (content: string) =>
    Effect.gen(function* () {
      const previous = process.env.YUKIOSHI_AUTH_CONTENT
      process.env.YUKIOSHI_AUTH_CONTENT = content
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          if (previous === undefined) delete process.env.YUKIOSHI_AUTH_CONTENT
          else process.env.YUKIOSHI_AUTH_CONTENT = previous
        }),
      )
    })

  it.live("reads YUKIOSHI_AUTH_CONTENT instead of the store", () =>
    Effect.gen(function* () {
      const store = new StandIn()
      yield* start(store, (credentials) => credentials.create({ integrationID: openai, value: key("stored") }))
      yield* environment(JSON.stringify(old("from-env")))
      yield* start(store, (credentials) =>
        Effect.gen(function* () {
          const [found] = yield* credentials.list(openai)
          expect((yield* credentials.get(found!.id))?.value).toEqual(key("from-env"))
          yield* credentials.update(found!.id, { value: key("renewed") })
          expect(yield* secrets(credentials)).toEqual(["renewed"])
        }),
      )
      expect(yield* columns).not.toContain("renewed")
      process.env.YUKIOSHI_AUTH_CONTENT = "{}"
      expect(yield* start(store, secrets)).toEqual([])
      process.env.YUKIOSHI_AUTH_CONTENT = "not json"
      expect(yield* start(store, secrets)).toEqual(["stored"])
    }),
  )
})
