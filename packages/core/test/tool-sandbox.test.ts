import fs from "fs/promises"
import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Config } from "@yukioshi/core/config"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { FileAccess } from "@yukioshi/core/file-access"
import { FileMutation } from "@yukioshi/core/file-mutation"
import { FileWrite } from "@yukioshi/core/file-write"
import { Flag } from "@yukioshi/core/flag"
import { Formatter } from "@yukioshi/core/formatter"
import { Location } from "@yukioshi/core/location"
import { LSP } from "@yukioshi/core/lsp"
import { Permission } from "@yukioshi/core/permission"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { Tool } from "@yukioshi/core/tool"
import { EditTool } from "@yukioshi/core/tool/plugin/edit"
import { PatchTool } from "@yukioshi/core/tool/plugin/patch"
import { WriteTool } from "@yukioshi/core/tool/plugin/write"
import { Document, Info } from "@yukioshi/schema/config"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { location } from "./fixture/location"
import { withTempDir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { executeTool, lspStandIn, registerToolPlugin, toolIdentity } from "./lib/tool"

const toolsNode = makeLocationNode({
  name: "test/sandboxed-file-tools",
  layer: Layer.effectDiscard(
    Effect.all(
      [
        registerToolPlugin(WriteTool.Plugin),
        registerToolPlugin(EditTool.Plugin),
        registerToolPlugin(PatchTool.Plugin),
      ],
      { discard: true },
    ),
  ),
  deps: [
    Tool.node,
    FileAccess.node,
    FileMutation.node,
    FileWrite.node,
    Formatter.node,
    Location.node,
    Permission.node,
    Config.node,
    Flag.node,
    LSP.node,
  ],
})

// A project with the sandbox turned on, a folder outside of it, and permission rules that allow everything.
const withSandbox = <A, E>(
  body: (input: {
    readonly run: (name: string, input: object) => Effect.Effect<unknown>
    readonly project: string
    readonly outside: string
  }) => Effect.Effect<A, E>,
) =>
  withTempDir((tmp) =>
    Effect.gen(function* () {
      const project = path.join(tmp.path, "project")
      const outside = path.join(tmp.path, "outside")
      yield* Effect.promise(() => Promise.all([fs.mkdir(project), fs.mkdir(outside)]))
      return yield* Effect.gen(function* () {
        const registry = yield* Tool.Service
        return yield* body({
          project,
          outside,
          run: (name, input) =>
            executeTool(registry, {
              sessionID: Session.ID.make("ses_tool_sandbox_test"),
              ...toolIdentity,
              call: { type: "tool-call" as const, id: `call-${name}`, name, input },
            }),
        })
      }).pipe(
        Effect.provide(
          AppNodeBuilder.build(LayerNode.group([Tool.node, toolsNode]), [
            Location.node.replace(
              Layer.succeed(
                Location.Service,
                Location.Service.of(location({ directory: AbsolutePath.make(project) })),
              ),
            ),
            Formatter.node.replace(Layer.mock(Formatter.Service, { file: () => Effect.succeed(false) })),
            LSP.node.replace(lspStandIn),
            Permission.node.replace(permissionLayer({ assert: () => Effect.void })),
            Config.node.replace(
              Config.testLayer([new Document({ type: "document", info: new Info({ sandbox: { enabled: true } }) })]),
            ),
          ]),
        ),
      )
    }),
  )

const denied = (file: string) => ({
  status: "error",
  error: { message: expect.stringContaining(`Sandbox denied write access to ${file}`) },
})

const read = (file: string) => Effect.promise(() => fs.readFile(file, "utf8").catch(() => undefined))

const it = testEffect(Layer.succeed(Flag.Overrides, undefined))

describe("file tools under a required sandbox", () => {
  it.live("write is held to the write policy", () =>
    withSandbox(({ run, project, outside }) =>
      Effect.gen(function* () {
        const file = path.join(outside, "new.txt")
        expect(yield* run("write", { path: file, content: "x" })).toMatchObject(denied(file))
        expect(yield* read(file)).toBeUndefined()

        expect(yield* run("write", { path: "new.txt", content: "x" })).toMatchObject({ status: "completed" })
        expect(yield* read(path.join(project, "new.txt"))).toBe("x")
      }),
    ),
  )

  it.live("edit is held to the write policy", () =>
    withSandbox(({ run, outside }) =>
      Effect.gen(function* () {
        const file = path.join(outside, "kept.txt")
        yield* Effect.promise(() => fs.writeFile(file, "before"))
        expect(yield* run("edit", { path: file, oldString: "before", newString: "after" })).toMatchObject(denied(file))
        expect(yield* read(file)).toBe("before")
      }),
    ),
  )

  it.live("patch is held to the write policy, move destinations included", () =>
    withSandbox(({ run, project, outside }) =>
      Effect.gen(function* () {
        const source = path.join(project, "kept.txt")
        const moved = path.join(outside, "moved.txt")
        yield* Effect.promise(() => fs.writeFile(source, "before\n"))
        const patchText = `*** Begin Patch\n*** Update File: kept.txt\n*** Move to: ${moved}\n@@\n-before\n+after\n*** End Patch`
        expect(yield* run("patch", { patchText })).toMatchObject(denied(moved))
        expect(yield* read(source)).toBe("before\n")
        expect(yield* read(moved)).toBeUndefined()
      }),
    ),
  )
})
