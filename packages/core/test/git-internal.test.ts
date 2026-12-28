import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { internalGitArgs, internalGitEnvironment, internalGitTimeout } from "../src/git-internal.js"

describe("internal git calls", () => {
  test("switch the file-system monitor off before the git command", () => {
    expect(internalGitArgs(["status", "--porcelain"])).toEqual([
      "-c",
      "core.fsmonitor=false",
      "-c",
      `core.hooksPath=${os.devNull}`,
      "status",
      "--porcelain",
    ])
  })

  test("never prompt for a credential, and keep the caller's variables and our secrets out", () => {
    process.env.YUKIOSHI_PASSWORD = "lease"
    try {
      const env = internalGitEnvironment({ GIT_INDEX_FILE: "/tmp/index", GIT_TERMINAL_PROMPT: "1" })
      expect(env.GIT_TERMINAL_PROMPT).toBe("0")
      expect(env.GCM_INTERACTIVE).toBe("never")
      expect(env.GIT_INDEX_FILE).toBe("/tmp/index")
      expect(env.YUKIOSHI_PASSWORD).toBeUndefined()
    } finally {
      delete process.env.YUKIOSHI_PASSWORD
    }
  })

  test("have a time limit of two minutes unless YUKIOSHI_GIT_TIMEOUT_MS sets another", () => {
    const saved = process.env.YUKIOSHI_GIT_TIMEOUT_MS
    try {
      delete process.env.YUKIOSHI_GIT_TIMEOUT_MS
      expect(internalGitTimeout()).toBe(120_000)
      process.env.YUKIOSHI_GIT_TIMEOUT_MS = "5000"
      expect(internalGitTimeout()).toBe(5000)
    } finally {
      if (saved === undefined) delete process.env.YUKIOSHI_GIT_TIMEOUT_MS
      else process.env.YUKIOSHI_GIT_TIMEOUT_MS = saved
    }
  })
})

describe("internal git runs no hook of the repository", () => {
  test("a post-checkout hook does not run for an internal checkout", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-hook-"))
    const mark = path.join(dir, "hook-ran.txt")
    await Bun.$`git init -q -b main`.cwd(dir).quiet()
    await Bun.$`git -c user.name=T -c user.email=t@example.test commit -q --allow-empty -m one`.cwd(dir).quiet()
    const hook = path.join(dir, ".git", "hooks", "post-checkout")
    await fs.writeFile(hook, `#!/bin/sh\ntouch ${JSON.stringify(mark)}\n`, { mode: 0o755 })
    await Bun.$`git checkout -q -b other`.cwd(dir).quiet()
    await fs.rm(mark, { force: true })
    await Bun.$`git ${internalGitArgs(["checkout", "-q", "main"])}`.cwd(dir).quiet()
    expect(await fs.stat(mark).then(() => true, () => false)).toBe(false)
  })
})

describe("sync the user started", () => {
  test("may show the credential helper's dialog: git is not told to stay silent", () => {
    // What the user set is passed on (CI runners set it), so it is taken out to see what is added.
    const own = process.env.GCM_INTERACTIVE
    delete process.env.GCM_INTERACTIVE
    const env = internalGitEnvironment({}, { interactive: true })
    if (own !== undefined) process.env.GCM_INTERACTIVE = own
    expect(env.GCM_INTERACTIVE).toBeUndefined()
    expect(env.GIT_TERMINAL_PROMPT).toBeUndefined()
  })
})
