import { expect } from "bun:test"
import { Context, Effect, Layer } from "effect"
import { HttpEffect, HttpRouter, HttpServer } from "effect/http"
import { tmpdirScoped } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { createRoutes } from "../src/routes"

it.live("stores the permission mode of a session and reads what a child inherits", () =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped("opencode-permission-mode-")
    const context = yield* Layer.build(
      createRoutes({
        database: { path: ":memory:" },
        models: { fetch: false },
        fs: { filewatcher: false },
        config: { directory: tmp.path },
      }).pipe(Layer.provide(HttpServer.layerServices)),
    )
    const handler = Context.get(context, HttpRouter.HttpRouter).asHttpEffect().pipe(HttpEffect.toWebHandlerWith(context))
    const request = (method: string, url: string, body?: unknown) =>
      Effect.promise(async () => {
        const response = await handler(
          new Request(`http://127.0.0.1:4096${url}`, {
            method,
            headers: { host: "127.0.0.1:4096", "content-type": "application/json" },
            ...(body === undefined ? {} : { body: JSON.stringify(body) }),
          }),
        )
        return { status: response.status, body: await response.json().catch(() => undefined) }
      })

    const created = yield* request("POST", "/api/session", { location: { directory: tmp.path } })
    const id = created.body.data.id as string
    const url = `/api/session/${id}/permission/mode`
    expect(yield* request("GET", url)).toMatchObject({ status: 200, body: { data: { mode: "manual" } } })
    expect(yield* request("POST", url, { mode: "plan" })).toMatchObject({ status: 204 })
    expect(yield* request("GET", url)).toMatchObject({ status: 200, body: { data: { mode: "plan" } } })
    expect(yield* request("GET", `/api/session/${id}`)).toMatchObject({ body: { data: { permissionMode: "plan" } } })
    expect(yield* request("POST", url, { mode: "everything" })).toMatchObject({ status: 400 })
    expect(yield* request("GET", "/api/session/ses_missing/permission/mode")).toMatchObject({ status: 404 })
  }),
)
