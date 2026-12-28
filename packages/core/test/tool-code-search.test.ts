import { describe, expect } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { Effect, Layer } from "effect"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Indexing } from "@yukioshi/core/indexing/index"
import { Location } from "@yukioshi/core/location"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHost } from "@yukioshi/core/plugin/host"
import { Session } from "@yukioshi/core/session"
import { Tool } from "@yukioshi/core/tool"
import { CodeSearchTools } from "@yukioshi/core/tool/plugin/code-search"
import { Document, Event, Info } from "@yukioshi/schema/config"
import { testEffect } from "./lib/effect"
import { executeTool, toolIdentity } from "./lib/tool"
import { makePluginTestLayer } from "./plugin/fixture"

const DIMENSION = 8

// A loopback stand-in for an OpenAI-compatible embeddings API: every text gets the same vector, so any query matches.
const stub = Effect.acquireRelease(
  Effect.sync(() =>
    Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      async fetch(request) {
        const body = (await request.json()) as { input: string[] }
        const vector = Array.from({ length: DIMENSION }, (_, index) => (index === 0 ? 1 : 0))
        return Response.json({
          object: "list",
          model: "stub-embed",
          data: body.input.map((_, index) => ({ object: "embedding", index, embedding: vector })),
          usage: { prompt_tokens: 1, total_tokens: 1 },
        })
      },
    }),
  ),
  (server) => Effect.sync(() => server.stop(true)),
)

const documents = (indexing?: Record<string, unknown>) =>
  indexing === undefined
    ? []
    : [new Document({ type: "document", info: new Info({ indexing }) })]

const it = testEffect(Indexing.layer.pipe(Layer.provideMerge(makePluginTestLayer())))

const names = (registry: Tool.Interface) => registry.list().pipe(Effect.map((tools) => tools.map((tool) => tool.name)))

const search = (registry: Tool.Interface, query: string) =>
  executeTool(registry, {
    sessionID: Session.ID.make("ses_code_search_test"),
    ...toolIdentity,
    call: { type: "tool-call", id: `call-${query}`, name: "code_search", input: { query } },
  })

const register = Effect.gen(function* () {
  const plugins = yield* Plugin.Service
  yield* CodeSearchTools.Plugin.effect(yield* PluginHost.make(plugins, "test"))
})

describe("CodeSearchTools", () => {
  it.effect("the status reads the state and never starts indexing", () =>
    Effect.gen(function* () {
      const config = yield* Config.Test
      const location = yield* Location.Service
      const indexing = yield* Indexing.Service
      yield* config.setEntries(documents({ enabled: true, provider: "openai-compatible" }))
      const status = yield* indexing.status({ location })
      expect(status.state).toBe("standby")
      expect(status.message).toContain("base URL")

      yield* config.setEntries(documents())
      expect((yield* indexing.status({ location })).state).toBe("disabled")
    }),
  )

  it.live("is offered only while indexing.enabled is true, and reloads when config changes", () =>
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const config = yield* Config.Test
      const tools = yield* Tool.Service
      yield* config.setEntries(documents())
      yield* register
      expect(yield* names(tools)).not.toContain("code_search")

      yield* config.setEntries(documents({ enabled: true, provider: "openai-compatible" }))
      yield* bus.publish(Event.Updated, {})
      const deadline = Date.now() + 5_000
      while (!(yield* names(tools)).includes("code_search") && Date.now() < deadline) {
        yield* Effect.sleep("5 millis")
      }
      expect(yield* names(tools)).toContain("code_search")
    }),
  )

  it.effect("answers without starting anything when no embedding provider is configured", () =>
    Effect.gen(function* () {
      const config = yield* Config.Test
      const tools = yield* Tool.Service
      yield* config.setEntries(documents({ enabled: true, provider: "openai-compatible" }))
      yield* register
      const result = yield* search(tools, "validate user input")
      expect(result.status).toBe("completed")
      expect(result.output).toEqual({ count: 0 })
      expect(JSON.stringify(result.content)).toContain("isn't active yet")
    }),
  )

  // LanceDB has no build for Macs with an Intel processor.
  const storeTest = process.platform === "darwin" && process.arch === "x64" ? it.live.skip : it.live
  storeTest("indexes the project through the stub embedder and returns the file as a hit", () =>
    Effect.scoped(
      Effect.gen(function* () {
      const config = yield* Config.Test
      const location = yield* Location.Service
      const tools = yield* Tool.Service
      const endpoint = yield* stub
      yield* Effect.promise(() =>
        fs.writeFile(
          path.join(location.project.directory, "auth.ts"),
          "export function validateUserInput(input: string) {\n  return input.trim().length > 0\n}\n",
        ),
      )
      yield* config.setEntries(
        documents({
          enabled: true,
          provider: "openai-compatible",
          model: "stub-embed",
          dimension: DIMENSION,
          "openai-compatible": { baseUrl: `http://127.0.0.1:${endpoint.port}/v1`, apiKey: "stub" },
          vectorStore: "lancedb",
        }),
      )
      yield* register
      let found = ""
      const deadline = Date.now() + 30_000
      while (!found.includes("auth.ts") && Date.now() < deadline) {
        const result = yield* search(tools, "where do we validate user input")
        found = JSON.stringify(result)
        if (!found.includes("auth.ts")) yield* Effect.sleep("200 millis")
      }
      expect(found).toContain("auth.ts")
      }),
    ),
  )
})
