import { expect } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Effect, Layer } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { InstructionBuiltIns } from "@yukioshi/core/instructions/builtins"
import { Location } from "@yukioshi/core/location"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Global } from "@yukioshi/util/global"
import { location } from "../fixture/location"
import { testEffect } from "../lib/effect"
import { readInitial } from "../lib/instructions"

const project = await fs.mkdtemp(path.join(os.tmpdir(), "soul-project-"))
const config = await fs.mkdtemp(path.join(os.tmpdir(), "soul-config-"))
await fs.writeFile(path.join(project, "SOUL.md"), "PROJECT-SOUL-MARK")
await fs.mkdir(path.join(project, ".yukioshi"))
await fs.writeFile(path.join(project, ".yukioshi", "SOUL.md"), "PROJECT-SOUL-MARK")

const it = testEffect(
  AppNodeBuilder.build(InstructionBuiltIns.node, [
    Location.node.replace(
      Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(project) }))),
    ),
    Global.node.replace(Global.layerWith({ config, tmp: os.tmpdir() })),
  ]),
)

const text = Effect.gen(function* () {
  const builtins = yield* InstructionBuiltIns.Service
  return JSON.stringify(yield* readInitial(yield* builtins.load()))
})

it.effect("SOUL.md is read from the config folder only, and adds nothing while that file is missing", () =>
  Effect.gen(function* () {
    const without = yield* text
    expect(without).not.toContain("PROJECT-SOUL-MARK")
    expect(without).not.toContain("SOUL")
    yield* Effect.promise(() => fs.writeFile(path.join(config, "SOUL.md"), "USER-SOUL-MARK"))
    const withFile = yield* text
    expect(withFile).toContain("USER-SOUL-MARK")
    expect(withFile).not.toContain("PROJECT-SOUL-MARK")
  }),
)
