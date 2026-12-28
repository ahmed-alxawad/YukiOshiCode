export * as ConfigMcpPlugin from "./mcp.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Document, type Entry } from "@yukioshi/schema/config"
import type { ServerConfig } from "@yukioshi/schema/mcp"
import { Effect, Stream } from "effect"
import { Config } from "../../config.js"
import { Mcp } from "../../mcp/index.js"

export const Plugin = define({
  id: "opencode.config.mcp",
  effect: Effect.fn(function* (ctx) {
    yield* register(ctx.event.subscribe({ types: ["config.updated"] }))
  }),
})

/**
 * Servers after every layer, lowest priority first. A definition replaces the one before it. A switch (0.4.2 `enabled`)
 * sets `disabled` on the server it names, last switch wins, wherever the definition sits, as 0.4.2's deep merge did.
 * `unmatched` names the switches that no layer defines a server for.
 */
export function mergeServers(documents: readonly Document[]) {
  const servers = new Map<string, ServerConfig>()
  const switches = new Map<string, boolean>()
  for (const document of documents) {
    for (const [name, entry] of Object.entries(document.info.mcp?.servers ?? {})) {
      if (entry.type === undefined) switches.set(name, entry.disabled)
      else servers.set(name, entry)
    }
  }
  const unmatched: string[] = []
  for (const [name, disabled] of switches) {
    const server = servers.get(name)
    if (server) servers.set(name, { ...server, disabled })
    else unmatched.push(name)
  }
  return { servers, unmatched }
}

export const register = Effect.fn("ConfigMCPPlugin.register")(function* (
  events: Stream.Stream<{ readonly type: string }, unknown>,
) {
  const config = yield* Config.Service
  const mcp = yield* Mcp.Service
  const loaded = { entries: [] as Entry[] }
  const warnUnmatched = (entries: readonly Entry[]) =>
    Effect.forEach(
      mergeServers(entries.filter((entry): entry is Document => entry.type === "document")).unmatched,
      (name) =>
        Effect.logWarning("configuration normalization diagnostic", {
          path: `$.mcp.${name}`,
          kind: "unsupported",
          action: "omitted enabled-only legacy MCP entry: no configuration defines this server",
        }),
    )

  yield* events.pipe(
    Stream.filter((event) => event.type === "config.updated"),
    Stream.runForEach(() =>
      config.entries().pipe(
        Effect.tap((entries) => Effect.sync(() => (loaded.entries = entries))),
        Effect.tap(warnUnmatched),
        Effect.andThen(mcp.reload()),
        Effect.catchCause((cause) => Effect.logError("failed to reload MCP config", { cause })),
      ),
    ),
    Effect.ignore,
    Effect.forkScoped({ startImmediately: true }),
  )

  // Subscribe before the initial load so updates racing it trigger a rebuild.
  loaded.entries = yield* config.entries()
  yield* warnUnmatched(loaded.entries)
  yield* mcp.transform((editor) => {
    const documents = loaded.entries.filter((entry): entry is Document => entry.type === "document")
    // Global timeout defaults merge in config order; each server can override them.
    const timeout = Object.assign(
      {},
      ...documents.flatMap((entry) => (entry.info.mcp?.timeout ? [entry.info.mcp.timeout] : [])),
    )
    const { servers } = mergeServers(documents)
    for (const [name, server] of servers) {
      if (editor.get(name)) continue
      editor.set(name, { ...server, timeout: { ...timeout, ...server.timeout } })
    }
  })
})
