export * as CodeModeApi from "./api.js"

import { makeGlobalNode } from "@yukioshi/util/effect/app-node"
import { Context, Effect, Layer } from "effect"

export interface Interface {
  readonly fetch: (request: Request) => Effect.Effect<Response, Error>
}

/** Sends a Code Mode `yukioshi://` request to this process's YukiOshi API. The server provides the real one. */
export class Service extends Context.Service<Service, Interface>()("@yukioshi/CodeModeApi") {}

const failing = (message: string): Interface => ({ fetch: () => Effect.fail(new Error(message)) })

export const unavailable = failing("yukioshi:// URLs are unavailable in this environment.")

export const disabled = failing(
  'yukioshi:// URLs are off. In a local or dev build, enable them with YUKIOSHI_FLAGS=opencode_api or "experimental": { "opencode_api": true }.',
)

export const node = makeGlobalNode({
  service: Service,
  layer: Layer.succeed(Service, unavailable),
  deps: [],
})

/**
 * The API path and query an `yukioshi:///api/...` URL names.
 * Only that form is accepted: no host (which keeps `yukioshi://<host>/` free for reaching another server later) and
 * nothing outside `/api/`.
 */
export function path(raw: string) {
  const parsed = URL.parse(raw)
  if (!parsed || !raw.startsWith("yukioshi:///") || !parsed.pathname.startsWith("/api/"))
    return Effect.fail(
      new TypeError(`Invalid yukioshi URI "${raw}": use yukioshi:///api/..., for example "yukioshi:///api/session".`),
    )
  return Effect.succeed(`${parsed.pathname}${parsed.search}`)
}
