// YukiOshi reads settings, sign-ins, plugins and downloaded programs from its own folders when it starts,
// so commands must not create or change anything there, also a name that does not exist yet.
import { describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdtempSync, realpathSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { ChildProcess } from "effect/unstable/process"
import * as Sandbox from "@yukioshi/sandbox"
import { Global } from "@yukioshi/core/global"
import { ShellSandbox } from "@yukioshi/core/shell-sandbox"

function sh(directory: string, script: string) {
  const profile = ShellSandbox.profile({ directory, worktree: directory }, { enabled: true })
  return Effect.runPromise(
    Sandbox.run(
      profile,
      Effect.gen(function* () {
        const launch = yield* Sandbox.prepareCommand(
          ChildProcess.make(script, [], { cwd: directory, shell: "/bin/sh" }),
          directory,
          process.env,
        )
        if (launch._tag !== "StandardCommand") return yield* Effect.die("expected one command")
        return spawnSync(launch.command, [...launch.args], { cwd: directory, encoding: "utf8" }).status
      }).pipe(Effect.scoped),
    ),
  )
}

const writes = (file: string) => `mkdir -p "$(dirname '${file}')" 2>/dev/null; echo x > '${file}'`
const refused = [
  path.join(Global.Path.data, "new-name.json"),
  path.join(Global.Path.data, "snapshot", "new", "config"),
  path.join(Global.Path.cache, "models.json"),
  path.join(Global.Path.cache, "packages", "plugin", "index.js"),
  path.join(Global.Path.config, "new.json"),
  path.join(Global.Path.state, "new.json"),
]
const allowed = [
  path.join(Global.Path.log, "yk-probe.log"),
  path.join(Global.Path.repos, "yk-probe"),
  path.join(Global.Path.cache, "sandbox", "yk-probe"),
]

describe.skipIf(process.platform === "win32")("YukiOshi's folders in the shell sandbox", () => {
  for (const [name, root] of [
    ["beside the project", () => realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "yk-project-")))],
    // A project that contains the data folder, as a project in the home folder does.
    ["inside the project", () => path.dirname(Global.Path.data)],
  ] as const) {
    test(`are read-only, new names too, ${name}`, async () => {
      const directory = root()
      for (const file of refused) {
        rmSync(file, { force: true })
        await sh(directory, writes(file))
        expect([file, existsSync(file)]).toEqual([file, false])
      }
      for (const file of allowed) {
        expect([file, await sh(directory, writes(file))]).toEqual([file, 0])
        rmSync(file, { force: true })
      }
    })
  }
})
