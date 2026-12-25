import { describe, expect, test } from "bun:test"
import { Global } from "@yukioshi/core/global"
import { ShellSandbox } from "@yukioshi/core/shell-sandbox"
import { Effect } from "effect"
import { mkdtempSync, realpathSync } from "node:fs"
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

  test("gives the notice about the Windows sandbox once", () => {
    expect(ShellSandbox.windowsNotice("linux")).toBeUndefined()
    const notice = ShellSandbox.windowsNotice("win32")
    expect(notice).toContain("programs in the project folder run restricted")
    expect(notice).toContain('"enabled": false')
    expect(ShellSandbox.windowsNotice("win32")).toBeUndefined()
  })
})
