import { expect } from "bun:test"
import fs from "node:fs"
import path from "node:path"
import { Effect } from "effect"
import type { Profile } from "@yukioshi/sandbox"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Config } from "@yukioshi/core/config"
import { Location } from "@yukioshi/core/location"
import { Shell } from "@yukioshi/core/shell"
import * as ShellSandbox from "@yukioshi/core/shell-sandbox"
import { Global } from "@yukioshi/util/global"
import { PersistentPty } from "@yukioshi/core/persistent-pty"
import { disabledPersistentPtyLayer } from "./fixture/persistent-pty"
import { tempGlobalLayer } from "./fixture/global"
import { tempLocationLayer } from "./fixture/location"
import { it } from "./lib/effect"

const shellLayer = AppNodeBuilder.build(Shell.node, [
  Location.node.replace(tempLocationLayer),
  Global.node.replace(tempGlobalLayer),
  Config.node.replace(Config.testLayer()),
  PersistentPty.node.replace(disabledPersistentPtyLayer),
])

// Git's sh cannot start in the Windows sandbox while another MSYS program runs outside it.
const SHELL = process.platform === "win32" ? "pwsh" : "sh"

// Runs one command to its end in one Shell service, so the id stays known to it.
const runToEnd = (command: string, sandbox?: Profile) =>
  Effect.gen(function* () {
    const shell = yield* Shell.Service
    const started = yield* shell.create({ shell: SHELL, command, timeout: 0, sandbox })
    return yield* shell.wait(started.id)
  }).pipe(Effect.provide(shellLayer))

// Writes one file inside the project folder and one in the home folder, which is outside the sandbox.
const writeBoth = (inside: string, outside: string) =>
  `echo inside > '${inside}'; echo outside > '${outside}'; echo done`

it.live("a sandboxed command can write its project but not the home folder", () =>
  Effect.gen(function* () {
    const inside = path.join(Global.Path.tmp, `sandbox-inside-${process.pid}.txt`)
    const outside = path.join(Global.Path.home, `sandbox-outside-${process.pid}.txt`)
    const profile = ShellSandbox.profile({ directory: Global.Path.tmp, worktree: Global.Path.tmp }, undefined)

    yield* runToEnd(writeBoth(inside, outside), profile)

    expect(fs.existsSync(inside)).toBe(true)
    expect(fs.existsSync(outside)).toBe(false)
  }),
)

it.live("the same command without a sandbox writes the home folder", () =>
  Effect.gen(function* () {
    const inside = path.join(Global.Path.tmp, `plain-inside-${process.pid}.txt`)
    const outside = path.join(Global.Path.home, `plain-outside-${process.pid}.txt`)

    yield* runToEnd(writeBoth(inside, outside))

    expect(fs.existsSync(inside)).toBe(true)
    expect(fs.existsSync(outside)).toBe(true)
  }),
)
