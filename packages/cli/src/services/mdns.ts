export * as Mdns from "./mdns"

import { Effect } from "effect"

const LOOPBACK = new Set(["127.0.0.1", "localhost", "::1"])

/**
 * Announces the server in the local network until the scope closes. Only for `--mdns`: nothing is sent by default, and a
 * server that only this computer can reach is not announced.
 */
export const publish = Effect.fnUntraced(function* (input: {
  readonly hostname: string
  readonly port: number
  readonly domain?: string
}) {
  if (LOOPBACK.has(input.hostname)) {
    yield* Effect.logWarning("mDNS enabled but hostname is loopback; skipping mDNS publish")
    return
  }
  const { Bonjour } = yield* Effect.promise(() => import("bonjour-service"))
  yield* Effect.acquireRelease(
    Effect.sync(() => {
      // A network without multicast must not stop the server.
      const bonjour = new Bonjour(undefined, () => {})
      bonjour
        .publish({
          name: `yukioshi-${input.port}`,
          type: "http",
          host: input.domain ?? "yukioshi.local",
          port: input.port,
          txt: { path: "/" },
        })
        .on("error", () => {})
      return bonjour
    }),
    (bonjour) =>
      Effect.sync(() => {
        bonjour.unpublishAll()
        bonjour.destroy()
      }),
  )
})
