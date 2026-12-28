import { describe, expect } from "bun:test"
import { Effect, Layer, Schema } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Config } from "@yukioshi/core/config"
import { Flag } from "@yukioshi/core/flag"
import { Image } from "@yukioshi/core/image"
import { LSP } from "@yukioshi/core/lsp"
import { Permission } from "@yukioshi/core/permission"
import { Tool } from "@yukioshi/core/tool"
import { LspTool } from "@yukioshi/core/tool/plugin/lsp"
import { Document, Info, type Entry } from "@yukioshi/schema/config"
import { testEffect } from "./lib/effect"
import { imagePassthrough } from "./lib/image"
import { permissionLayer } from "./lib/permission"
import { registerToolPlugin } from "./lib/tool"

const decode = Schema.decodeUnknownSync(Info)
const document = (info: Record<string, unknown>) => new Document({ type: "document", info: decode(info) })

const permission = permissionLayer({ assert: () => Effect.void })

// The lsp tool exists only when two settings are on: the lsp_tool flag (0.4.2 `lsp_tool`) and the `lsp` config,
// which turns the language servers on. The tool plugin is real; the servers are a stand-in.
const layerFor = (entries: Entry[]) => {
  const flags = Flag.testLayer(entries)
  // The settings decide whether a language server is enabled, as the LSP service reads them.
  const serversOn = entries.some((entry) => entry.type === "document" && entry.info.lsp === true)
  const lsp = Layer.mock(LSP.Service, {
    hasClients: () => Effect.succeed(false),
    touchFile: () => Effect.void,
    diagnostics: () => Effect.succeed({}),
    request: () => Effect.succeed([]),
    status: () => Effect.succeed([]),
    enabled: () => Effect.succeed(serversOn),
  })
  return Layer.mergeAll(
    AppNodeBuilder.build(Tool.node, [
      Flag.node.replace(flags),
      Config.node.replace(Config.testLayer(entries)),
      Image.node.replace(imagePassthrough),
      LSP.node.replace(lsp),
      Permission.node.replace(permission),
    ]),
    flags,
    lsp,
    Config.testLayer(entries),
    permission,
  )
}

const names = Effect.gen(function* () {
  const tools = yield* Tool.Service
  return (yield* tools.list()).map((tool) => tool.name)
})

describe("lsp tool registration", () => {
  testEffect(layerFor([document({ experimental: { lsp_tool: true } })])).effect(
    "is absent when language servers are not on",
    () =>
      Effect.gen(function* () {
        yield* registerToolPlugin(LspTool.Plugin)
        expect(yield* names).not.toContain(LspTool.name)
      }),
  )

  testEffect(layerFor([document({ lsp: true }), document({ experimental: { lsp_tool: false } })])).effect(
    "is absent when the lsp_tool flag is off",
    () =>
      Effect.gen(function* () {
        yield* registerToolPlugin(LspTool.Plugin)
        expect(yield* names).not.toContain(LspTool.name)
      }),
  )

  testEffect(layerFor([document({ lsp: true }), document({ experimental: { lsp_tool: true } })])).effect(
    "is registered when the flag and the language servers are both on",
    () =>
      Effect.gen(function* () {
        yield* registerToolPlugin(LspTool.Plugin)
        expect(yield* names).toContain(LspTool.name)
      }),
  )
})
