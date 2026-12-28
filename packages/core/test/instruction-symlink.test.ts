import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { HttpClient, HttpClientResponse } from "effect/http"
import fs from "fs/promises"
import path from "path"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { ConfigInstructionPlugin } from "@yukioshi/core/config/plugin/instruction"
import { Environment } from "@yukioshi/core/environment/index"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { InstructionDiscovery } from "@yukioshi/core/instruction-discovery"
import { Location } from "@yukioshi/core/location"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Document, Info } from "@yukioshi/schema/config"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { location } from "./fixture/location"
import { tmpdirScoped } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import { trustLocation } from "./lib/project-trust"
import { host } from "./plugin/host"

const it = testEffect(Layer.empty)

const load = (input: { root: string; instructions: string[] }) => {
  const directory = AbsolutePath.make(input.root)
  const layer = Layer.mergeAll(
    AppNodeBuilder.build(
      LayerNode.group([
        InstructionDiscovery.node,
        Bus.node,
        Config.node,
        Environment.node,
        FSUtil.node,
        Global.node,
        Location.node,
        Watcher.node,
      ]),
      [
        Config.node.replace(
          Config.testLayer([new Document({ type: "document", info: new Info({ instructions: input.instructions }) })]),
        ),
        Global.node.replace(
          Global.layerWith({ config: path.join(input.root, "none"), home: path.join(input.root, "none") }),
        ),
        Location.node.replace(
          Layer.succeed(Location.Service, Location.Service.of(location({ directory }, { projectDirectory: directory }))),
        ),
        Watcher.node.replace(Watcher.testLayer),
      ],
    ),
    Watcher.testLayer,
    Layer.succeed(
      HttpClient.HttpClient,
      HttpClient.make((request) => Effect.succeed(HttpClientResponse.fromWeb(request, new Response(null)))),
    ),
  )
  return Effect.gen(function* () {
    yield* trustLocation()
    yield* ConfigInstructionPlugin.Plugin.effect(host())
    const files = yield* (yield* InstructionDiscovery.Service).list()
    if (!Array.isArray(files)) return yield* Effect.die("instructions unavailable")
    return files.map((file) => file.content).join("\n")
  }).pipe(Effect.provide(layer))
}

const write = (file: string, content: string) =>
  Effect.promise(async () => {
    await fs.mkdir(path.dirname(file), { recursive: true })
    await fs.writeFile(file, content)
  })

describe("instruction files that are links out of the project", () => {
  it.live("are not loaded, ordinary files and links inside the project are", () =>
    Effect.gen(function* () {
      const tmp = (yield* tmpdirScoped()).path
      const root = path.join(tmp, "project")
      yield* write(path.join(tmp, "secret.txt"), "TOP-SECRET")
      yield* write(path.join(root, "docs", "ok.md"), "DOCS-OK")
      yield* write(path.join(root, "real.md"), "LINKED-INSIDE")
      yield* Effect.promise(async () => {
        await fs.symlink(path.join(tmp, "secret.txt"), path.join(root, "AGENTS.md"))
        await fs.symlink(path.join(tmp, "secret.txt"), path.join(root, "docs", "rules.md"))
        await fs.symlink(path.join(root, "real.md"), path.join(root, "docs", "inside.md"))
      })

      const text = yield* load({ root, instructions: ["docs/*.md"] })
      expect(text).toContain("DOCS-OK")
      expect(text).toContain("LINKED-INSIDE")
      expect(text).not.toContain("TOP-SECRET")
    }),
  )
})
