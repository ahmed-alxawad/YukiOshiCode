import fs from "fs/promises"
import { existsSync, readFileSync, readlinkSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "fs"
import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Config } from "@yukioshi/core/config"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Environment } from "@yukioshi/core/environment/index"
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
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { hostEnvironmentLayer } from "./fixture/environment"
import { location } from "./fixture/location"
import { withTempDir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { registerToolPlugin, toolIdentity, lspStandIn } from "./lib/tool"

// The real write, edit and patch tools, called from a script: their own results are what the script records, so this
// pins the shape and wording each returns.

const writeNode = makeLocationNode({
  name: "test/write",
  layer: Layer.effectDiscard(registerToolPlugin(WriteTool.Plugin)),
  deps: [Tool.node, FileWrite.node, Config.node, Flag.node, LSP.node],
})

const editNode = makeLocationNode({
  name: "test/edit",
  layer: Layer.effectDiscard(registerToolPlugin(EditTool.Plugin)),
  deps: [
    Tool.node,
    FileWrite.node,
    FileMutation.node,
    Environment.node,
    Location.node,
    Permission.node,
    Config.node,
    Flag.node,
    LSP.node,
  ],
})

const patchNode = makeLocationNode({
  name: "test/patch",
  layer: Layer.effectDiscard(registerToolPlugin(PatchTool.Plugin)),
  deps: [
    Tool.node,
    FileAccess.node,
    FileMutation.node,
    FileWrite.node,
    Environment.node,
    Formatter.node,
    Location.node,
    Permission.node,
    Config.node,
    Flag.node,
    LSP.node,
  ],
})

const it = testEffect(Layer.succeed(Flag.Overrides, "full_codemode"))

const run = (directory: string, code: string, onAssert: (input: Permission.AssertInput) => void = () => {}) =>
  Effect.gen(function* () {
    const registry = yield* Tool.Service
    const snapshot = yield* registry.snapshot(undefined, { mode: { full: true, agents: false } })
    return yield* snapshot.execute({
      sessionID: Session.ID.make("ses_script_diffs"),
      ...toolIdentity,
      call: { type: "tool-call", id: "call-execute", name: "execute", input: { code } },
    })
  }).pipe(
    Effect.provide(
      AppNodeBuilder.build(
        LayerNode.group([
          Tool.node,
          FileAccess.node,
          FileMutation.node,
          FileWrite.node,
          writeNode,
          editNode,
          patchNode,
        ]),
        [
          Environment.node.replace(hostEnvironmentLayer),
          Location.node.replace(
            Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(directory) }))),
          ),
          Formatter.node.replace(Layer.mock(Formatter.Service, { file: () => Effect.succeed(false) })),
          Permission.node.replace(permissionLayer({ assert: (input) => Effect.sync(() => onAssert(input)) })),
          LSP.node.replace(lspStandIn),
          Config.node.replace(Config.testLayer()),
        ],
      ),
    ),
  )

describe("a script's changes from the real file tools", () => {
  it.live("records each write, edit and patch from the tool's own result", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        yield* Effect.promise(() => fs.writeFile(path.join(tmp.path, "old.txt"), "keep\n"))
        const result = yield* run(
          tmp.path,
          `await tools.write({ path: "a.txt", content: "one\\n" })
          await tools.edit({ path: "a.txt", oldString: "one", newString: "two" })
          await tools.patch({ patchText: "*** Begin Patch\\n*** Add File: b.txt\\n+b\\n*** Delete File: old.txt\\n*** End Patch" })
          await tools.write({ path: "a.txt", content: "three\\n" })
          return []`,
        )
        const files = (result.metadata?.files ?? []) as Array<Record<string, unknown>>
        expect(files.map(({ file, status, additions, deletions }) => [file, status, additions, deletions])).toEqual([
          ["a.txt", "added", 1, 0],
          ["a.txt", "modified", 1, 1],
          ["b.txt", "added", 1, 0],
          ["old.txt", "deleted", 0, 1],
          ["a.txt", "modified", undefined, undefined],
        ])
        expect(files.slice(0, 4).every((file) => typeof file.patch === "string")).toBe(true)
      }),
    ),
  )
})

describe("a Bun write checks the file again before it writes", () => {
  const stale = "The file changed while the question was open, read it again."
  const script = `await Bun.write("bun.txt", "after")\nreturn []`

  it.live("refuses when the file changes while the question is open", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const target = path.join(tmp.path, "bun.txt")
        yield* Effect.promise(() => fs.writeFile(target, "before"))
        const result = yield* run(tmp.path, script, (input) => {
          if (input.action === "edit") writeFileSync(target, "newer")
        })
        expect(JSON.stringify(result)).toContain(stale)
        expect(readFileSync(target, "utf8")).toBe("newer")
      }),
    ),
  )

  it.live("refuses when the file is created while the question is open", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const target = path.join(tmp.path, "bun.txt")
        const result = yield* run(tmp.path, script, (input) => {
          if (input.action === "edit") writeFileSync(target, "other")
        })
        expect(JSON.stringify(result)).toContain(stale)
        expect(readFileSync(target, "utf8")).toBe("other")
      }),
    ),
  )

  it.live("refuses when the file is deleted while the question is open", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const target = path.join(tmp.path, "bun.txt")
        yield* Effect.promise(() => fs.writeFile(target, "before"))
        const result = yield* run(tmp.path, script, (input) => {
          if (input.action === "edit") rmSync(target)
        })
        expect(JSON.stringify(result)).toContain(stale)
        expect(existsSync(target)).toBe(false)
      }),
    ),
  )

  it.live("refuses when the path becomes a symlink to other content while the question is open", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const target = path.join(tmp.path, "bun.txt")
        const first = path.join(tmp.path, "first.txt")
        const other = path.join(tmp.path, "other.txt")
        yield* Effect.promise(() => Promise.all([fs.writeFile(first, "before"), fs.writeFile(other, "before")]))
        yield* Effect.promise(() => fs.symlink(first, target))
        const result = yield* run(tmp.path, script, (input) => {
          if (input.action !== "edit") return
          unlinkSync(target)
          symlinkSync(other, target)
        })
        expect(JSON.stringify(result)).toContain(stale)
        expect(readlinkSync(target)).toBe(other)
        expect(readFileSync(first, "utf8")).toBe("before")
        expect(readFileSync(other, "utf8")).toBe("before")
      }),
    ),
  )
})
