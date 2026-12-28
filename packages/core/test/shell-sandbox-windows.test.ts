import { describe, expect, test } from "bun:test"
import { Global } from "@yukioshi/util/global"
import * as ShellSandbox from "@yukioshi/core/shell-sandbox"
import * as Sandbox from "@yukioshi/sandbox"
import { Effect, Redacted } from "effect"
import { ChildProcess } from "effect/process"
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync } from "node:fs"
import os from "node:os"
import path from "node:path"

const project = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-win-")))
const folders = { directory: project, worktree: project }

describe("shell sandbox on Windows", () => {
  // Nothing inside a writable folder can be kept back there, so the folders with settings,
  // approvals, credentials and programs are not writable at all.
  test("makes only the project, temporary files and checkouts writable", () => {
    const profile = ShellSandbox.profile(folders, undefined, "win32")
    const writable = profile.filesystem.allowWrite.map((rule) => rule.path)
    expect(writable).toContain(project)
    expect(writable).toContain(Global.Path.tmp)
    expect(writable).toContain(Global.Path.repos)
    for (const folder of [Global.Path.data, Global.Path.config, Global.Path.state, Global.Path.bin, Global.Path.cache, Global.Path.log])
      expect(writable).not.toContain(folder)
    expect(profile.filesystem.denyRead).toEqual([])
    for (const denied of profile.filesystem.denyWrite)
      for (const rule of writable) expect(path.relative(rule, denied.path).startsWith("..")).toBe(true)
  })

  // "unavailable" would run the command with the network the user asked to block.
  test("keeps the sandbox on for a blocked network, so that the command is refused", async () => {
    const before = process.env.YUKIOSHI_SANDBOX_DEFAULT
    delete process.env.YUKIOSHI_SANDBOX_DEFAULT
    try {
      const state = await Effect.runPromise(ShellSandbox.state(folders, { network: "deny" }, false, "win32"))
      expect(state).toMatchObject({ kind: "on", required: true })
    } finally {
      process.env.YUKIOSHI_SANDBOX_DEFAULT = before
    }
  })

  test("is off without a setting on Windows and not off on Linux and macOS", async () => {
    const before = process.env.YUKIOSHI_SANDBOX_DEFAULT
    delete process.env.YUKIOSHI_SANDBOX_DEFAULT
    try {
      const state = (platform: NodeJS.Platform, enabled?: boolean) =>
        Effect.runPromise(ShellSandbox.state(folders, { enabled }, false, platform))
      expect(await state("win32")).toEqual({ kind: "off" })
      expect(await state("win32", true)).toMatchObject({ kind: "on", required: true })
      // Whether it starts depends on the machine, but it is tried.
      for (const platform of ["linux", "darwin"] as const) expect((await state(platform)).kind).not.toBe("off")
    } finally {
      process.env.YUKIOSHI_SANDBOX_DEFAULT = before
    }
  })

  test("gives the notice about the Windows sandbox once", () => {
    expect(ShellSandbox.windowsNotice("linux")).toBeUndefined()
    const notice = ShellSandbox.windowsNotice("win32")
    expect(notice).toContain("programs in the project folder run restricted")
    expect(notice).toContain('"enabled": false')
    expect(ShellSandbox.windowsNotice("win32")).toBeUndefined()
  })
})

// What the shell tools do, with the real helper program; the workflow names it. Other runs skip it.
describe.skipIf(process.platform !== "win32" || !process.env.YUKIOSHI_SANDBOX_WINDOWS_PATH)("on real Windows", () => {
  const root = () => realpathSync(mkdtempSync(path.join(os.homedir(), "yk-tools-")))

  async function command(cwd: string, extra: string, script: string, shell: string) {
    const state = await Effect.runPromise(
      ShellSandbox.state({ directory: cwd, worktree: cwd }, { enabled: true, writablePaths: [extra] }),
    )
    if (state.kind !== "on") throw new Error("expected the sandbox to be on")
    return Effect.runPromise(
      Sandbox.run(
        state.profile,
        Effect.gen(function* () {
          const made = yield* Sandbox.prepareCommand(ChildProcess.make(script, [], { cwd, shell }), cwd, process.env)
          if (made._tag !== "StandardCommand") throw new Error("expected one command")
          const plain = <T,>(word: T | Redacted.Redacted<T>) => (Redacted.isRedacted(word) ? Redacted.value(word) : word)
          const env = Object.fromEntries(Object.entries(made.options.env ?? {}).map(([name, value]) => [name, plain(value)]))
          return Bun.spawnSync([made.command, ...made.args.map(plain)], { cwd, env, timeout: 120_000 })
        }),
      ).pipe(Effect.scoped),
    )
  }

  test("writes inside, not outside, and refuses a folder that became a junction", async () => {
    const base = root()
    const [project, extra, outside] = ["project", "extra", "outside"].map((name) => path.join(base, name)) as [string, string, string]
    for (const folder of [project, extra, outside]) mkdirSync(folder)
    const target = path.join(outside, "made")

    const first = await command(project, extra, `echo x> made & echo x> "${target}" & echo x> "${path.join(extra, "made")}"`, "cmd.exe")
    expect(existsSync(path.join(project, "made")), first.stderr.toString()).toBe(true)
    expect(existsSync(path.join(extra, "made"))).toBe(true)
    expect(existsSync(target)).toBe(false)

    rmSync(extra, { recursive: true })
    symlinkSync(outside, extra, "junction")
    const second = await command(project, extra, `echo x> "${target}"`, "cmd.exe")
    expect(second.exitCode).toBe(125)
    expect(second.stderr.toString()).toContain("link or junction")
    expect(existsSync(target)).toBe(false)
    expect(Bun.spawnSync(["icacls", outside]).stdout.toString()).not.toContain("Mandatory Label")
  }, 300_000)

  // A known limit of the sandbox. The probe has to find it, or every command would fail.
  test("finds that Git Bash does not start while another one runs", async () => {
    // Not found from `git` on the PATH: the runner has that one in a folder of its own.
    const bash = path.join(process.env.ProgramFiles!, "Git", "bin", "bash.exe")
    const project = root()
    const outside = Bun.spawn([bash, "-c", "sleep 60"], { stdout: "ignore", stderr: "ignore" })
    await Bun.sleep(2000)
    try {
      const profile = ShellSandbox.profile({ directory: project, worktree: project }, { enabled: true })
      const failure = await Effect.runPromise(Sandbox.startFailure(profile, undefined, bash))
      expect(failure).toBeDefined()
    } finally {
      Bun.spawnSync(["taskkill", "/T", "/F", "/PID", String(outside.pid)])
    }
  }, 300_000)
})

describe("the AppContainer choice", () => {
  test("turns the sandbox on and requires it", async () => {
    const state = await Effect.runPromise(ShellSandbox.state(folders, { windows: "appcontainer" }, false, "win32"))
    expect(state).toMatchObject({ kind: "on", required: true, profile: { windows: "appcontainer" } })
    const off = await Effect.runPromise(ShellSandbox.state(folders, { windows: "appcontainer", enabled: false }, false, "win32"))
    expect(off.kind).toBe("off")
  })

  test("a project can choose it and cannot take it away", () => {
    expect(ShellSandbox.tighten(undefined, [{ windows: "appcontainer" }])).toEqual({ windows: "appcontainer" })
    expect(ShellSandbox.tighten({ windows: "appcontainer" }, [{ windows: "low-integrity" }])).toEqual({
      windows: "appcontainer",
    })
  })
})
