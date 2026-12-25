// When the sandbox is on: by default wherever it can be started, refused commands only when the user
// asked for it, off when the user turned it off.
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import * as Sandbox from "@yukioshi/sandbox"
import { sandboxState } from "../../src/tool/sandbox-profile"

const saved = process.env["YUKIOSHI_SANDBOX_DEFAULT"]
let directory = ""

beforeEach(() => {
  delete process.env["YUKIOSHI_SANDBOX_DEFAULT"]
  directory = mkdtempSync(path.join(os.tmpdir(), "yk-default-"))
})
afterEach(() => {
  if (saved !== undefined) process.env["YUKIOSHI_SANDBOX_DEFAULT"] = saved
  rmSync(directory, { recursive: true, force: true })
})

const state = (cfg?: Parameters<typeof sandboxState>[1], remote = false) =>
  Effect.runPromise(sandboxState({ directory, worktree: directory } as Parameters<typeof sandboxState>[0], cfg, remote))

describe("sandbox default", () => {
  test("without a setting it is on where it starts, and says why not and how to fix it elsewhere", async () => {
    const result = await state()
    if (process.platform === "win32") {
      expect(result.kind).toBe("unavailable")
      if (result.kind === "unavailable") expect(result.notice).toContain("reinstall YukiOshi Code")
      return
    }
    const failure = await Effect.runPromise(Sandbox.startFailure(Sandbox.shellProfile({
      project: [directory],
      writable: [],
      protected: [],
      temporary: path.join(directory, "tmp"),
      home: directory,
      network: "allow",
    })))
    if (failure) expect(result.kind).toBe("unavailable")
    else expect(result).toMatchObject({ kind: "on", required: false })
  })

  test("enabled: true is required, so a command is refused where the sandbox cannot run", async () => {
    expect(await state({ enabled: true })).toMatchObject({ kind: "on", required: true })
  })

  test("enabled: false turns it off", async () => {
    expect(await state({ enabled: false })).toEqual({ kind: "off" })
  })

  test("a docker or ssh shell is not sandboxed unless asked for", async () => {
    expect(await state(undefined, true)).toEqual({ kind: "off" })
    expect(await state({ enabled: true }, true)).toMatchObject({ kind: "on" })
  })
})
