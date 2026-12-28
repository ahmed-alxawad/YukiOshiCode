import path from "path"
import fs from "fs/promises"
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

const discover = (root: string, directory: string, options?: { global?: boolean }) =>
  ConfigDiscovery.discover({ system: false, ...options }).pipe(
    Effect.provide(
      Layer.mergeAll(
        AppNodeBuilder.build(FSUtil.node),
        Global.layerWith({ config: path.join(root, "config"), home: path.join(root, "home") }),
        Layer.succeed(
          Location.Service,
          Location.Service.of(location({ directory: AbsolutePath.make(directory) }, { projectDirectory: AbsolutePath.make(directory) })),
        ),
      ),
    ),
  )

// Released versions read the user's own ~/.opencode and ~/.yukioshi wherever they were started.
describe("ConfigDiscovery home folders", () => {
  for (const place of ["outside", path.join("home", "project")])
    it.live(`reads ~/.opencode and ~/.yukioshi last for a project in ${place}`, () =>
      Effect.acquireDisposable(Effect.promise(() => tmpdir())).pipe(
        Effect.flatMap((tmp) =>
          Effect.gen(function* () {
            const root = yield* Effect.promise(() => fs.realpath(tmp.path))
            const project = path.join(root, place)
            const own = [".opencode", ".yukioshi"].map((name) => path.join(root, "home", name))
            yield* Effect.promise(() =>
              Promise.all([...own, path.join(project, ".opencode")].map((dir) => fs.mkdir(dir, { recursive: true }))),
            )
            const present = (yield* discover(root, project)).project.filter((item) => item.present)
            expect(present.map((item) => String(item.path))).toEqual([path.join(project, ".opencode"), ...own])
            // Without the user's own settings, a folder outside home sees none of them.
            if (place !== "outside") return
            const none = (yield* discover(root, project, { global: false })).project.filter((item) => item.present)
            expect(none.map((item) => String(item.path))).toEqual([path.join(project, ".opencode")])
          }),
        ),
      ),
    )
})
