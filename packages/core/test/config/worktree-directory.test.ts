import { describe, expect } from "bun:test"
import { mkdir, mkdtemp, rm, symlink } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Config } from "@yukioshi/core/config"
import { ConfigObservers } from "@yukioshi/core/config/plugin/observers"
import { Location } from "@yukioshi/core/location"
import { WorktreeStrategies } from "@yukioshi/core/worktree/strategies"
import { Global } from "@yukioshi/util/global"
import { Effect, Stream } from "effect"
import { it } from "../lib/effect"
import { host } from "../plugin/host"

/** The worktree folder the settings of one `yukioshi.json` in `folder` end up as, or none. */
const configured = Effect.fnUntraced(function* (input: {
  folder: string
  directory: string
  project: string
  global: string
}) {
  const seen: string[] = []
  const entries = [
    {
      type: "document",
      path: path.join(input.folder, "yukioshi.json"),
      info: { worktree: { directory: input.directory } },
    },
  ]
  yield* ConfigObservers.worktree.effect(host({ event: { subscribe: () => Stream.empty } as never })).pipe(
    Effect.provideService(Config.Service, {
      entries: () => Effect.succeed(entries as never),
      changes: () => Stream.empty,
    } as never),
    Effect.provideService(WorktreeStrategies.Service, {
      reload: () => Effect.void,
      transform: (apply: (editor: WorktreeStrategies.Editor) => void) =>
        Effect.sync(() => apply({ configure: (settings: { directory: string }) => seen.push(settings.directory) } as never)),
    } as never),
    Effect.provideService(Location.Service, {
      project: { canonical: input.project },
    } as never),
    Effect.provideService(Global.Service, Global.make({ config: input.global })),
    Effect.scoped,
  )
  return seen
})

describe("ConfigObservers.worktree", () => {
  it.live("ignores a project's folder that leaves the project through a link, not the user's own", () =>
    Effect.gen(function* () {
      if (process.platform === "win32") return
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-worktree-dir-")))
      const project = path.join(base, "project")
      const global = path.join(base, "config")
      yield* Effect.promise(async () => {
        await Promise.all([mkdir(project), mkdir(global), mkdir(path.join(base, "outside"))])
        await symlink(path.join(base, "outside"), path.join(project, "out"))
        await symlink(path.join(base, "missing"), path.join(project, "dangling"))
      })
      for (const directory of ["out", "out/trees", "dangling"])
        expect(yield* configured({ folder: project, directory, project, global })).toEqual([])
      expect(yield* configured({ folder: project, directory: "trees", project, global })).toEqual([
        path.join(project, "trees"),
      ])
      expect(yield* configured({ folder: global, directory: "out", project, global })).toEqual([path.join(project, "out")])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )
})
