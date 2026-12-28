import type { YukiOshiClient } from "@yukioshi/client"
import { Effect, Schedule } from "effect"

// Catalog reads return whatever is loaded, and a cold Location lists no plugins until its first activation.
// One-shot commands read once and exit, so they wait for that activation first. The MCP list is the read that the
// server answers only after it, however long it takes; the limit only guards against an activation that hangs.
// The plugin list is then read again for a server that answers the MCP list earlier.
export const waitForPlugins = (client: YukiOshiClient, directory: string) =>
  Effect.tryPromise((signal) => client.mcp.list({ location: { directory } }, { signal })).pipe(
    Effect.timeout("2 minutes"),
    Effect.ignore,
    Effect.andThen(
      Effect.tryPromise((signal) => client.plugin.list({ location: { directory } }, { signal })).pipe(
        Effect.repeat({
          until: (plugins) => plugins.data.length > 0,
          schedule: Schedule.spaced("25 millis").pipe(Schedule.upTo({ duration: "5 seconds" })),
        }),
        Effect.ignore,
      ),
    ),
  )
