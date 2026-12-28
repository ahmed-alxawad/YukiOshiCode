export * as CodeGraphTools from "./code-graph.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Effect, Schema } from "effect"
import { Permission } from "../../permission.js"
import { CodeGraphService } from "@yukioshi/code-graph"
import { CodeGraph } from "../../code-graph.js"
import { Config } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"

const Path = Schema.String.check(Schema.isMinLength(1))
const Limit = Schema.Int.check(Schema.isGreaterThanOrEqualTo(1), Schema.isLessThanOrEqualTo(100))
const Depth = Schema.Int.check(Schema.isGreaterThanOrEqualTo(1), Schema.isLessThanOrEqualTo(8))

export const Input = Schema.Union([
  Schema.Struct({
    operation: Schema.Literal("status").annotate({ description: "Show provider availability and graph freshness." }),
  }),
  Schema.Struct({
    operation: Schema.Literal("refresh").annotate({ description: "Rebuild the graph with the configured provider." }),
  }),
  Schema.Struct({
    operation: Schema.Literal("find_symbols"),
    query: Path.annotate({ description: "Substring to find in symbol names." }),
    limit: Schema.optionalKey(Limit).annotate({ description: "Maximum results (default 20, max 100)." }),
  }),
  Schema.Struct({
    operation: Schema.Literal("neighbors"),
    path: Path.annotate({ description: "Workspace-relative file path." }),
    depth: Schema.optionalKey(Depth).annotate({ description: "Traversal depth (default 1, max 8)." }),
    limit: Schema.optionalKey(Limit).annotate({ description: "Maximum results (default 20, max 100)." }),
  }),
  Schema.Struct({
    operation: Schema.Literal("path"),
    from: Path.annotate({ description: "Workspace-relative starting file path." }),
    to: Path.annotate({ description: "Workspace-relative destination file path." }),
  }),
  Schema.Struct({
    operation: Schema.Literal("important_files"),
    limit: Schema.optionalKey(Limit).annotate({ description: "Maximum results (default 20, max 100)." }),
  }),
])

const Status = Schema.Struct({
  provider: Schema.Literals(["graphify", "local", "none"]),
  available: Schema.Boolean,
  fresh: Schema.Boolean,
  builtAt: Schema.optionalKey(Schema.String),
  nodeCount: Schema.Int,
  edgeCount: Schema.Int,
  message: Schema.String,
  degraded: Schema.Boolean,
  notInstalled: Schema.optionalKey(Schema.Boolean),
})

const Symbol = Schema.Struct({
  name: Schema.String,
  kind: Schema.Literals(["function", "class", "interface", "type", "variable", "method", "module", "enum", "other"]),
  path: Schema.String,
  line: Schema.optionalKey(Schema.Int),
  exported: Schema.optionalKey(Schema.Boolean),
})

const Neighbor = Schema.Struct({
  path: Schema.String,
  relation: Schema.Literals([
    "imports",
    "imported_by",
    "calls",
    "called_by",
    "tests",
    "tested_by",
    "contains",
    "related",
  ]),
  distance: Schema.Int,
  via: Schema.optionalKey(Schema.String),
})

const ImportantFile = Schema.Struct({ path: Schema.String, score: Schema.Number })

export const Output = Schema.Struct({
  operation: Schema.Literals(["status", "refresh", "find_symbols", "neighbors", "path", "important_files"]),
  status: Schema.optionalKey(Status),
  symbols: Schema.optionalKey(Schema.Array(Symbol)),
  neighbors: Schema.optionalKey(Schema.Array(Neighbor)),
  path: Schema.optionalKey(Schema.Array(Schema.String)),
  files: Schema.optionalKey(Schema.Array(ImportantFile)),
})

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error))

export const Plugin = {
  id: "yukioshi.tool.code-graph",
  effect: Effect.fn("CodeGraphTools.Plugin")(function* (ctx: Context) {
    const graph = yield* CodeGraphService
    const permission = yield* Permission.Service
    const config = yield* Config.Service
    // Off unless the user's config (or a trusted project) turns code_graph on; config changes reload the tool.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), (entries) => CodeGraph.settings(entries).enabled)

    yield* ctx.tool
      .transform((editor) => {
        if (CodeGraph.settings(loaded.entries).enabled !== true) return
        editor.add({
          name: "code_graph",
          description:
            "Query repository structure signals: graph status, find_symbols, neighbors, path, and important_files. Use workspace-relative file paths. Structural results are retrieval hints; read the source before editing. The refresh operation may run the configured graph generator.",
          input: Input,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            Effect.gen(function* () {
              yield* permission.assert({
                action: "code_graph",
                resources: [input.operation],
                save: ["*"],
                metadata: input,
                ...Permission.invocation(context),
              })

              const output = yield* Effect.tryPromise({
                try: async () => {
                  switch (input.operation) {
                    case "status":
                      return { operation: input.operation, status: await graph.provider.status() }
                    case "refresh":
                      return { operation: input.operation, status: await graph.provider.refresh() }
                    case "find_symbols":
                      return {
                        operation: input.operation,
                        symbols: await graph.provider.findSymbols({ text: input.query, limit: input.limit ?? 20 }),
                      }
                    case "neighbors":
                      return {
                        operation: input.operation,
                        neighbors: await graph.provider.neighbors({
                          path: input.path,
                          depth: input.depth ?? 1,
                          limit: input.limit ?? 20,
                        }),
                      }
                    case "path":
                      {
                        const path = await graph.provider.path(input.from, input.to)
                        return { operation: input.operation, ...(path ? { path } : {}) }
                      }
                    case "important_files":
                      return {
                        operation: input.operation,
                        files: await graph.provider.importantFiles(input.limit ?? 20),
                      }
                  }
                },
                catch: (error) => new ToolFailure({ message: `Code graph ${input.operation} failed: ${errorMessage(error)}` }),
              })
              return { output }
            }).pipe(
              Effect.mapError((error) =>
                error instanceof ToolFailure ? error : new ToolFailure({ message: errorMessage(error), error }),
              ),
            ),
        })
      },
      )
      .pipe(Effect.orDie)
  }),
}
