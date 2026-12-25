import { describe, expect, test } from "bun:test"
import { Config } from "@yukioshi/core/config"
import { ShellSandbox } from "@yukioshi/core/shell-sandbox"
import * as Sandbox from "@yukioshi/sandbox"
import { Effect } from "effect"
import { ChildProcess } from "effect/unstable/process"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"

const document = (file: string, sandbox: object) =>
  new Config.Document({ type: "document", path: file, info: new Config.Info({ sandbox }) })

describe("shell commands of the second shell tool", () => {
  // The same state and launch that core/src/tool/bash.ts uses, with a real process.
  test.skipIf(process.platform === "win32")("with enabled: true write only inside the project", async () => {
    const base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-v2-")))
    const project = path.join(base, "project")
    mkdirSync(project)
    const state = await Effect.runPromise(ShellSandbox.state({ directory: project, worktree: project }, { enabled: true }))
    if (state.kind !== "on") throw new Error("expected the sandbox to be on")
    const exit = (script: string) =>
      Effect.runPromise(
        Sandbox.run(
          state.profile,
          Effect.gen(function* () {
            const command = yield* Sandbox.prepareCommand(
              ChildProcess.make(script, [], { cwd: project, shell: "/bin/sh" }),
              project,
              process.env,
            )
            if (command._tag !== "StandardCommand") throw new Error("expected one command")
            return spawnSync(command.command, [...command.args], { env: command.options.env as NodeJS.ProcessEnv }).status
          }),
        ).pipe(Effect.scoped),
      )
    expect(await exit("echo ok > inside")).toBe(0)
    expect(await exit(`echo no > '${base}/outside'`)).not.toBe(0)
    expect(existsSync(path.join(base, "outside"))).toBe(false)
    rmSync(base, { recursive: true, force: true })
  })
})

describe("sandbox settings of the config files", () => {
  test("a project file can only make the sandbox stricter", () => {
    const loose = document("/work/yukioshi.json", { enabled: false, network: "allow", writablePaths: ["/"], readablePaths: ["~/.netrc"] })
    expect(Config.sandbox([loose], "/home/u/.config/yukioshi")).toBeUndefined()
    const strict = document("/work/yukioshi.json", { enabled: true, network: "deny" })
    const own = document("/home/u/.config/yukioshi/yukioshi.json", { enabled: false, writablePaths: ["/x"] })
    expect(Config.sandbox([own, strict], "/home/u/.config/yukioshi")).toEqual({
      enabled: true,
      network: "deny",
      writablePaths: ["/x"],
    })
  })
})
