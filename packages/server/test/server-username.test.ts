import { expect } from "bun:test"
import { Effect } from "effect"
import { HttpServer } from "effect/http"
import { it } from "../../core/test/lib/effect"
import { ServerProcess } from "../src/process"

it.live("basic auth uses the configured username and refuses the default one", () =>
  Effect.gen(function* () {
    const server = yield* ServerProcess.start<never, never>({
      hostname: "127.0.0.1",
      port: 0,
      password: "secret",
      username: "ops",
      app: { version: "test-version" },
      database: { path: ":memory:" },
      models: { fetch: false },
    })
    const url = new URL("/api/info", HttpServer.formatAddress(server.address))
    const withUser = (user: string) => fetch(url, { headers: { authorization: `Basic ${btoa(`${user}:secret`)}` } })

    const accepted = yield* Effect.promise(() => withUser("ops"))
    const refused = yield* Effect.promise(() => withUser("yukioshi"))

    expect(accepted.status).toBe(200)
    expect(refused.status).toBe(401)
  }),
)
