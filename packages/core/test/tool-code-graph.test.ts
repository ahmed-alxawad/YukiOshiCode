import fs from "node:fs/promises"
import path from "node:path"
import { describe, expect, test } from "bun:test"
import { Effect, Layer, Schema } from "effect"
import * as CodeGraph from "@yukioshi/code-graph"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { CodeGraph as CoreCodeGraph } from "@yukioshi/core/code-graph"
import { Config } from "@yukioshi/core/config"
import { Image } from "@yukioshi/core/image"
import { LSP } from "@yukioshi/core/lsp"
import { Permission } from "@yukioshi/core/permission"
import { Session } from "@yukioshi/core/session"
import { Tool } from "@yukioshi/core/tool"
import { CodeGraphTools } from "@yukioshi/core/tool/plugin/code-graph"
import { Document, Info, type Entry } from "@yukioshi/schema/config"
import { testEffect } from "./lib/effect"
import { imagePassthrough } from "./lib/image"
import { lspStandIn } from "./lib/tool"
import { permissionLayer } from "./lib/permission"
import { executeTool, registerToolPlugin, toolIdentity } from "./lib/tool"
import { tmpdir } from "./fixture/tmpdir"

const decode = Schema.decodeUnknownSync(Info)
const document = (info: Record<string, unknown>) => new Document({ type: "document", info: decode(info) })

const provider = new CodeGraph.LocalSymbolGraphProvider()
provider.load({
  builtAt: "now",
  files: [
    {
      path: "src/entry.ts",
      imports: ["src/store.ts"],
      symbols: [{ name: "startApp", kind: "function", line: 4, exported: true }],
    },
    {
      path: "src/store.ts",
      imports: [],
      symbols: [{ name: "Store", kind: "class", line: 1, exported: true }],
    },
  ],
})

const assertions: Permission.AssertInput[] = []
const permission = permissionLayer({ assert: (input) => Effect.sync(() => void assertions.push(input)) })

// The tool plugin is real; the graph service and the config are stand-ins, so the registration gate is what is tested.
const replacements = (entries: Entry[]) => [
  Config.node.replace(Config.testLayer(entries)),
  Image.node.replace(imagePassthrough),
  LSP.node.replace(lspStandIn),
  Permission.node.replace(permission),
]

const layerFor = (entries: Entry[]) =>
  Layer.mergeAll(
    AppNodeBuilder.build(Tool.node, replacements(entries)),
    Config.testLayer(entries),
    Layer.succeed(CodeGraph.CodeGraphService, { provider }),
    permission,
  )

const enabled = [document({ code_graph: { enabled: true } })]

describe("code_graph registration", () => {
  testEffect(layerFor([])).effect("is absent when code_graph is not enabled", () =>
    Effect.gen(function* () {
      yield* registerToolPlugin(CodeGraphTools.Plugin)
      const tools = yield* Tool.Service
      expect((yield* tools.list()).map((tool) => tool.name)).not.toContain("code_graph")
    }),
  )

  testEffect(layerFor(enabled)).effect("is registered and answers symbol queries when enabled", () =>
    Effect.gen(function* () {
      yield* registerToolPlugin(CodeGraphTools.Plugin)
      const tools = yield* Tool.Service
      expect((yield* tools.list()).map((tool) => tool.name)).toContain("code_graph")
      const result = yield* executeTool(tools, {
        sessionID: Session.ID.make("ses_code_graph_test"),
        ...toolIdentity,
        call: {
          type: "tool-call",
          id: "call-find-symbols",
          name: "code_graph",
          input: { operation: "find_symbols", query: "start" },
        },
      })
      expect(result.status).toBe("completed")
      expect(result.output).toMatchObject({
        operation: "find_symbols",
        symbols: [{ name: "startApp", path: "src/entry.ts", line: 4 }],
      })
      expect(assertions.map((input) => [input.action, input.resources])).toContainEqual([
        "code_graph",
        ["find_symbols"],
      ])
    }),
  )
})

describe("code_graph settings and trust", () => {
  test("a later document that sets only timeoutMs keeps enabled and command of the earlier one", () => {
    const merged = CoreCodeGraph.settings([
      document({ code_graph: { enabled: true, command: "graphify" } }),
      document({ code_graph: { timeoutMs: 5000 } }),
    ])
    expect(merged).toMatchObject({ enabled: true, command: "graphify", timeoutMs: 5000 })
  })

  test("the project's Graphify graph answers a symbol query without any command", async () => {
    await using tmp = await tmpdir("yuki-cg-")
    await fs.mkdir(path.join(tmp.path, "graphify-out"), { recursive: true })
    await fs.writeFile(
      path.join(tmp.path, "graphify-out", "graph.json"),
      JSON.stringify({
        nodes: [{ id: "b", label: "b", type: "function", source_file: "src/b.ts", line: 2 }],
        links: [],
      }),
    )
    const graph = CoreCodeGraph.providerFor({}, { root: tmp.path, trusted: false })
    expect((await graph.status()).available).toBe(true)
    expect((await graph.findSymbols({ text: "b" })).map((symbol) => symbol.path)).toContain("src/b.ts")
  })

  test("a trusted project runs the graph command on refresh, an untrusted one does not", async () => {
    await using tmp = await tmpdir("yuki-cg-")
    const marker = path.join(tmp.path, "ran")
    const input = { command: process.execPath, args: ["-e", `require("fs").writeFileSync(${JSON.stringify(marker)}, "")`] }
    const target = (trusted: boolean) => CoreCodeGraph.providerFor(input, { root: tmp.path, trusted })

    await target(false).refresh()
    expect(await fs.stat(marker).then(() => true, () => false)).toBe(false)

    await target(true).refresh()
    expect(await fs.stat(marker).then(() => true, () => false)).toBe(true)
  })
})
