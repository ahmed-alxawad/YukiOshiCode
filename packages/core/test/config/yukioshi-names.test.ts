import fs from "fs/promises"
import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { ConfigDiscovery } from "@yukioshi/core/config/discovery"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { AbsolutePath } from "@yukioshi/core/schema"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { location } from "../fixture/location"
import { tmpdir } from "../fixture/tmpdir"
import { testEffect } from "../lib/effect"

const it = testEffect(Layer.empty)

describe("config names of released versions", () => {
  // An update must not silently drop the settings and permission rules people already have.
  it.live("reads yukioshi.json files and .yukioshi directories, above the opencode ones", () =>
    Effect.acquireDisposable(Effect.promise(() => tmpdir())).pipe(
      Effect.flatMap((tmp) =>
        Effect.gen(function* () {
          const root = yield* Effect.promise(() => fs.realpath(tmp.path))
          const project = path.join(root, "project")
          yield* Effect.promise(async () => {
            await fs.mkdir(path.join(project, ".yukioshi"), { recursive: true })
            await fs.mkdir(path.join(project, ".opencode"), { recursive: true })
            for (const name of ["opencode.json", "yukioshi.json"]) await fs.writeFile(path.join(project, name), "{}")
          })

          const sources = yield* ConfigDiscovery.discover({ system: false }).pipe(
            Effect.provide(
              Layer.mergeAll(
                AppNodeBuilder.build(FSUtil.node),
                Global.layerWith({ config: path.join(root, "global"), home: path.join(root, "home") }),
                Layer.succeed(
                  Location.Service,
                  Location.Service.of(
                    location({ directory: AbsolutePath.make(project) }, { projectDirectory: AbsolutePath.make(project) }),
                  ),
                ),
              ),
            ),
          )

          // Later entries win.
          expect(sources.direct.filter((file) => file.startsWith(project)).map((file) => path.basename(file))).toEqual([
            "opencode.json",
            "opencode.jsonc",
            "yukioshi.json",
            "yukioshi.jsonc",
          ])
          expect(sources.project.filter((entry) => entry.present).map((entry) => path.basename(entry.path))).toEqual([
            ".opencode",
            ".yukioshi",
          ])
        }),
      ),
    ),
  )
})
