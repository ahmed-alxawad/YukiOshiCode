export * as CodeSearchTools from "./code-search.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Effect, Schema } from "effect"
import { Config } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"
import { Indexing } from "../../indexing/index.js"
import { IndexingSettings } from "../../indexing/settings.js"
import { Permission } from "../../permission.js"

export const Input = Schema.Struct({
  query: Schema.String.check(Schema.isMinLength(1)).annotate({
    description: "Natural-language description of the code you're looking for",
  }),
  limit: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1), Schema.isLessThanOrEqualTo(50))).annotate({
    description: "Maximum results to return (default 10, max 50)",
  }),
})
export type Input = typeof Input.Type

export const Output = Schema.Struct({ count: Schema.Int })
export type Output = typeof Output.Type

const DESCRIPTION =
  "Search the codebase by meaning, not just text (semantic/embedding-based search). Use this for conceptual queries like 'where do we validate user input' or 'rate limiting logic' that grep/glob would miss because the exact words don't appear in the code. The first call starts indexing in the background; until it finishes, results may be incomplete and the tool says so. grep/glob still work meanwhile."

const format = (hit: { path: string; startLine: number; endLine: number; text: string; score: number }) =>
  [`${hit.path}:${hit.startLine}-${hit.endLine} (score ${hit.score.toFixed(3)})`, "```", hit.text.trim(), "```"].join("\n")

export const Plugin = {
  id: "yukioshi.tool.code-search",
  effect: Effect.fn("CodeSearchTools.Plugin")(function* (ctx: Context) {
    const config = yield* Config.Service
    const indexing = yield* Indexing.Service
    const permission = yield* Permission.Service

    // Registered only while `indexing.enabled` is true in config; config changes reload the tool list.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), (entries) =>
      IndexingSettings.read(entries).enabled,
    )

    const run = Effect.fnUntraced(function* (input: Input, invocation: Parameters<typeof Permission.invocation>[0]) {
      yield* permission.assert({
        action: "code_search",
        resources: [input.query],
        save: ["*"],
        metadata: { query: input.query },
        ...Permission.invocation(invocation),
      })
      const { status, hits } = yield* indexing.search({
        location: ctx.location,
        query: input.query,
        limit: input.limit ?? 10,
      })
      if (status.state === "error") {
        return { output: { count: 0 }, content: `Indexing is in an error state: ${status.message}` }
      }
      // Standby covers "not started yet" and "enabled but not configured (no API key)"; nothing was searched.
      if (status.state === "standby" || status.state === "disabled") {
        return {
          output: { count: 0 },
          content: `Codebase indexing isn't active yet (${status.message}). grep/glob still work in the meantime.`,
        }
      }
      const blocks = hits.map(format)
      const note =
        status.state === "indexing"
          ? "\n\n(Indexing is still in progress - results may be incomplete. grep/glob cover the rest of the codebase in the meantime.)"
          : ""
      if (blocks.length === 0 && status.state === "indexing") {
        return {
          output: { count: 0 },
          content: `The index is still being built, so nothing was found yet. Try again later; grep/glob work meanwhile.`,
        }
      }
      if (blocks.length === 0) {
        return { output: { count: 0 }, content: `No semantic matches for "${input.query}".${note}` }
      }
      return { output: { count: blocks.length }, content: blocks.join("\n\n") + note }
    })

    yield* ctx.tool
      .transform((editor) => {
        if (!IndexingSettings.read(loaded.entries).enabled) return
        editor.add({
          name: "code_search",
          description: DESCRIPTION,
          input: Input,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            run(input, context).pipe(
              Effect.mapError((error) => new ToolFailure({
                  message: `Code search failed: ${error instanceof Error ? error.message : String(error)}`,
                  error,
                })),
            ),
        })
      })
      .pipe(Effect.orDie)
  }),
}
