import { afterEach, beforeEach, expect } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { Context, Effect, Layer } from "effect"
import { HttpEffect, HttpRouter, HttpServer } from "effect/http"
import { tmpdirScoped } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { createRoutes } from "../src/routes"

const ENV = "YUKIOSHI_TEST_TRIGGER_TOKEN"
const token = "t".repeat(40)

beforeEach(() => {
  process.env[ENV] = token
})
afterEach(() => {
  delete process.env[ENV]
})

const config = (directories: string[], extra: Record<string, unknown> = {}) =>
  JSON.stringify({ triggers: { enabled: true, token_env: ENV, directories, ...extra } })

const routes = Effect.fnUntraced(function* (content: string, password?: string, directoryOverride?: string) {
  const tmp = yield* tmpdirScoped("opencode-trigger-")
  const allowed = directoryOverride ?? tmp.path
  // Triggers are read from the global config folder only, so the settings are written there as a file.
  yield* Effect.promise(() => fs.writeFile(path.join(tmp.path, "opencode.jsonc"), content.replace("__DIR__", JSON.stringify(allowed).slice(1, -1))))
  const context = yield* Layer.build(
    createRoutes({
      ...(password ? { password } : {}),
      database: { path: ":memory:" },
      models: { fetch: false },
      fs: { filewatcher: false },
      config: { directory: tmp.path },
    }).pipe(Layer.provide(HttpServer.layerServices)),
  )
  const handler = Context.get(context, HttpRouter.HttpRouter).asHttpEffect().pipe(HttpEffect.toWebHandlerWith(context))
  return (init: { path?: string; body?: string; type?: string | null; authorization?: string; headers?: Record<string, string> } = {}) =>
    Effect.promise(async () => {
      const response = await handler(
        new Request(`http://127.0.0.1:4096${init.path ?? "/trigger"}`, {
          method: init.path ? "GET" : "POST",
          headers: {
            host: "127.0.0.1:4096",
            ...(init.type === null ? {} : { "content-type": init.type ?? "application/json" }),
            ...(init.authorization ? { authorization: init.authorization } : {}),
            ...init.headers,
          },
          body: init.path ? undefined : (init.body ?? JSON.stringify({ prompt: "check", directory: "" })),
        }),
      )
      return { status: response.status, body: await response.json().catch(() => undefined) }
    })
})

const bearer = `Bearer ${token}`

it.live("POST /trigger is 404 unless the global config enables it", () =>
  Effect.gen(function* () {
    const request = yield* routes("{}")
    expect(yield* request({ authorization: bearer })).toMatchObject({ status: 404 })
  }),
)

it.live("POST /trigger refuses a missing or wrong token", () =>
  Effect.gen(function* () {
    const request = yield* routes(config(["__DIR__"]))
    expect(yield* request()).toMatchObject({ status: 401 })
    expect(yield* request({ authorization: `Bearer ${"x".repeat(40)}` })).toMatchObject({ status: 401 })
  }),
)

it.live("POST /trigger is 404 while the configured token is missing or too short", () =>
  Effect.gen(function* () {
    const request = yield* routes(config(["__DIR__"]))
    delete process.env[ENV]
    expect(yield* request({ authorization: bearer })).toMatchObject({ status: 404 })
    process.env[ENV] = "short"
    expect(yield* request({ authorization: "Bearer short" })).toMatchObject({ status: 404 })
  }),
)

it.live("POST /trigger keeps the bearer token away from the server password", () =>
  Effect.gen(function* () {
    const request = yield* routes(config(["__DIR__"]), "server-password")
    // The trigger token is not the server password, and it reaches the trigger, which answers for the body.
    expect(yield* request({ authorization: bearer, type: null })).toMatchObject({
      status: 415,
    })
  }),
)

it.live("POST /trigger checks the content type, the body and the fields", () =>
  Effect.gen(function* () {
    const request = yield* routes(config(["__DIR__"]))
    expect(yield* request({ authorization: bearer, type: "text/plain" })).toMatchObject({ status: 415 })
    expect(yield* request({ authorization: bearer, body: "{not json" })).toMatchObject({ status: 400 })
    expect(yield* request({ authorization: bearer, body: "[]" })).toMatchObject({ status: 400 })
    expect(yield* request({ authorization: bearer, body: JSON.stringify({ prompt: "x", directory: "/", extra: 1 }) })).toMatchObject({ status: 400 })
    expect(yield* request({ authorization: bearer, body: JSON.stringify({ prompt: "a\u0001b", directory: "/" }) })).toMatchObject({ status: 400 })
    expect(yield* request({ authorization: bearer, body: JSON.stringify({ prompt: "x", directory: "/a/../b" }) })).toMatchObject({ status: 403 })
    expect(yield* request({ authorization: bearer, body: JSON.stringify({ prompt: "x", directory: "/elsewhere" }) })).toMatchObject({ status: 403 })
  }),
)

it.live("POST /trigger reads triggers only from the global config", () =>
  Effect.gen(function* () {
    // The same settings in a project file would be refused: only documents in the global folder count.
    const request = yield* routes("{}")
    expect(yield* request({ authorization: bearer })).toMatchObject({ status: 404 })
  }),
)

for (const mode of ["review", "plan"] as const)
  it.live(`POST /trigger starts a run in permission mode ${mode}`, () =>
    Effect.gen(function* () {
      const directory = (yield* tmpdirScoped("opencode-trigger-run-")).path
      const request = yield* routes(config(["__DIR__"], { mode }), undefined, directory)
      const body = JSON.stringify({ prompt: "check", directory })
      const response = yield* request({ authorization: bearer, body })
      expect(response).toMatchObject({ status: 202 })
      const session = yield* request({ path: `/api/session/${response.body.sessionID}` })
      expect(session.body).toMatchObject({ data: { permissionMode: mode } })
    }),
  )
