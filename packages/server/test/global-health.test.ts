import { expect } from "bun:test"
import { Effect } from "effect"
import { tmpdirScoped } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { serveRoutes } from "./fixture/routes"

it.live("answers GET /global/health for a signed-in caller only", () =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped("global-health-")
    const server = yield* serveRoutes({
      password: "secret",
      app: { name: "test", version: "1.2.3", channel: "test" },
      database: { path: ":memory:" },
      models: { fetch: false },
      fs: { filewatcher: false },
      config: { directory: tmp.path },
    })
    const get = (authorization?: string) =>
      Effect.promise(() =>
        server.fetch("http://127.0.0.1:4096/global/health", {
          headers: { host: "127.0.0.1:4096", ...(authorization ? { authorization } : {}) },
        }),
      )

    expect((yield* get()).status).toBe(401)
    const response = yield* get(`Basic ${btoa("yukioshi:secret")}`)
    expect(response.status).toBe(200)
    expect(yield* Effect.promise(() => response.json())).toEqual({ healthy: true, version: "1.2.3" })
  }),
)
