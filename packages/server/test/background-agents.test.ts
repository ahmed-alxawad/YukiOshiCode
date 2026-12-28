import { expect } from "bun:test"
import { Effect } from "effect"
import { tmpdirScoped } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { serveRoutes } from "./fixture/routes"

// The TUI's setup and settings calls, through the real routes. With no backend program in this build the feature is
// not available: the answers say so, and nothing starts a backend.
it.live("answers the background agents settings and setup for a signed-in caller only", () =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped("background-agents-")
    const server = yield* serveRoutes({
      password: "secret",
      app: { name: "test", version: "1.2.3", channel: "test" },
      database: { path: ":memory:" },
      models: { fetch: false },
      fs: { filewatcher: false },
      config: { directory: tmp.path },
    })
    const auth = `Basic ${btoa("yukioshi:secret")}`
    const get = (path: string, authorization?: string) =>
      Effect.promise(() =>
        server.fetch(`http://127.0.0.1:4096${path}`, {
          headers: { host: "127.0.0.1:4096", ...(authorization ? { authorization } : {}) },
        }),
      )

    expect((yield* get("/api/experimental/background-agents/settings")).status).toBe(401)
    const settings = yield* get("/api/experimental/background-agents/settings", auth)
    expect(settings.status).toBe(200)
    const body = (yield* Effect.promise(() => settings.json())) as Record<string, unknown>
    const data = body.data as Record<string, unknown>
    expect(data.available).toBe(false)
    expect(JSON.stringify(body)).not.toMatch(/password|token|sha256/i)

    const setup = yield* get("/api/experimental/background-agents/setup?agent=claude", auth)
    expect(setup.status).toBe(200)
    const setupBody = (yield* Effect.promise(() => setup.json())) as { data: { enabled: boolean; blocked?: string } }
    expect(setupBody.data.enabled).toBe(false)
    // The reason must survive the answer: the TUI shows it to the user.
    expect(setupBody.data.blocked).toBe("no-backend")
  }),
)
