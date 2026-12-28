import { describe, expect } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { Effect, Layer } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Config } from "@yukioshi/core/config"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Environment } from "@yukioshi/core/environment/index"
import { FileAccess } from "@yukioshi/core/file-access"
import { Flag } from "@yukioshi/core/flag"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { Ripgrep } from "@yukioshi/core/ripgrep"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { GlobTool } from "@yukioshi/core/tool/plugin/glob"
import { GrepTool } from "@yukioshi/core/tool/plugin/grep"
import { Tool } from "@yukioshi/core/tool"
import { location } from "./fixture/location"
import { tmpdirScoped } from "./fixture/tmpdir"
import { it } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { executeTool, registerToolPlugin, toolIdentity } from "./lib/tool"

const sessionID = Session.ID.make("ses_file_protection_test")
const toolsNode = makeLocationNode({
  name: "test/file-protection-plugins",
  layer: Layer.effectDiscard(Effect.all([registerToolPlugin(GlobTool.Plugin), registerToolPlugin(GrepTool.Plugin)])),
  deps: [
    Config.node,
    Environment.node,
    FileAccess.node,
    Flag.node,
    Location.node,
    Permission.node,
    Ripgrep.node,
    Tool.node,
  ],
})

/** A project with a protected folder outside it, and links from the project to the outside. */
const project = Effect.gen(function* () {
  const tmp = yield* tmpdirScoped()
  const root = path.join(tmp.path, "project")
  const outside = path.join(tmp.path, "outside")
  yield* Effect.promise(async () => {
    await fs.mkdir(path.join(root, ".git"), { recursive: true })
    await fs.mkdir(path.join(outside, ".ssh"), { recursive: true })
    await fs.writeFile(path.join(outside, ".ssh", "id_rsa"), "needle\n")
    await fs.writeFile(path.join(outside, "plain.txt"), "needle\n")
    await fs.writeFile(path.join(root, "visible.txt"), "needle\n")
    await fs.writeFile(path.join(root, ".env"), "needle\n")
    await fs.writeFile(path.join(root, ".env.example"), "needle\n")
    await fs.symlink(path.join(outside, ".ssh"), path.join(root, "keys"))
    await fs.symlink(path.join(outside, ".ssh", "id_rsa"), path.join(root, "key.txt"))
    await fs.symlink(path.join(outside, ".ssh", "new"), path.join(root, "dangling"))
    await fs.symlink(path.join(outside, "plain.txt"), path.join(root, "out.txt"))
    await fs.symlink("loop", path.join(root, "loop"))
  })
  return { root, outside }
})

const provide = (directory: string) =>
  Effect.provide(
    AppNodeBuilder.build(LayerNode.group([Tool.node, toolsNode, FileAccess.node, Environment.node]), [
      Config.node.replace(Config.testLayer()),
      Location.node.replace(
        Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(directory) }))),
      ),
      Permission.node.replace(permissionLayer({ assert: () => Effect.void })),
    ]),
  )

const call = (name: "glob" | "grep", input: unknown) => ({
  sessionID,
  ...toolIdentity,
  call: { type: "tool-call" as const, id: `call-${name}`, name, input },
})

describe("protected paths behind links and searches", () => {
  it.live("refuses a path that lands on a protected place", () =>
    Effect.gen(function* () {
      const dirs = yield* project
      yield* Effect.gen(function* () {
        const access = yield* FileAccess.Service
        for (const file of ["keys/id_rsa", "keys", "key.txt", "dangling", "loop", "../outside/.ssh"]) {
          const result = yield* access.resolve({ path: file }).pipe(Effect.result)
          expect([file, result._tag]).toEqual([file, "Failure"])
        }
      }).pipe(provide(dirs.root))
    }),
  )

  it.live("asks for the folder a link leaves the project for", () =>
    Effect.gen(function* () {
      const dirs = yield* project
      yield* Effect.gen(function* () {
        const access = yield* FileAccess.Service
        const target = yield* access.resolve({ path: "out.txt" })
        const real = yield* Effect.promise(() => fs.realpath(dirs.outside))
        // Permission resources are written with forward slashes on Windows too.
        expect(target.externalDirectory?.resource).toBe(path.join(real, "*").replaceAll("\\", "/"))
        expect((yield* access.resolve({ path: "visible.txt" })).externalDirectory).toBeUndefined()
      }).pipe(provide(dirs.root))
    }),
  )

  it.live("judges a file by the project, not by the session's folder", () =>
    Effect.gen(function* () {
      const dirs = yield* project
      yield* Effect.gen(function* () {
        const access = yield* FileAccess.Service
        const environment = yield* Environment.Service
        const base = {
          absolute: AbsolutePath.make(path.join(dirs.root, ".git")),
          environment: { id: environment.id },
        }
        const result = yield* access.resolve({ path: "config", base }).pipe(Effect.result)
        expect(result._tag).toBe("Failure")
      }).pipe(provide(dirs.root))
    }),
  )

  for (const folder of ["keys", "../outside/.ssh", ".git"]) {
    for (const name of ["grep", "glob"] as const) {
      it.live(`${name} refuses to search ${folder}`, () =>
        Effect.gen(function* () {
          const dirs = yield* project
          yield* Effect.gen(function* () {
            const registry = yield* Tool.Service
            const result = yield* executeTool(
              registry,
              call(name, { pattern: name === "glob" ? "**/*" : "needle", path: folder }),
            )
            expect(result.status).toBe("error")
          }).pipe(provide(dirs.root))
        }),
      )
    }
  }

  it.live("leaves protected files out of search results", () =>
    Effect.gen(function* () {
      const dirs = yield* project
      yield* Effect.gen(function* () {
        const registry = yield* Tool.Service
        const grep = yield* executeTool(registry, call("grep", { pattern: "needle", path: "." }))
        const glob = yield* executeTool(registry, call("glob", { pattern: "**/*", hidden: true }))
        const outside = yield* executeTool(registry, call("grep", { pattern: "needle", path: "../outside" }))
        const text = JSON.stringify([grep.output, glob.output, outside.output])
        expect(text).toContain("visible.txt")
        expect(text).toContain(".env.example")
        expect(text).toContain("plain.txt")
        expect(text).not.toContain('.env"')
        expect(text).not.toContain("id_rsa")
      }).pipe(provide(dirs.root))
    }),
  )
})
