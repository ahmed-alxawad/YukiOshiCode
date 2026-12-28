import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { removeStaleIndexLock } from "../src/git.js"

// Windows has no owner id for the lock, so the decision must not depend on process.getuid.
async function repositoryWithOldLock() {
  const worktree = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-lock-"))
  await fs.mkdir(path.join(worktree, ".git"))
  const lock = path.join(worktree, ".git", "index.lock")
  await fs.writeFile(lock, "")
  const old = new Date(Date.now() - 2 * 60 * 60 * 1000)
  await fs.utimes(lock, old, old)
  return { worktree, lock }
}

describe("stale index.lock", () => {
  test("is removed on Windows even when the process has no user id", async () => {
    const { worktree, lock } = await repositoryWithOldLock()
    const getuid = process.getuid
    try {
      Object.defineProperty(process, "getuid", { value: undefined, configurable: true })
      await removeStaleIndexLock(worktree, "win32")
      expect(await fs.stat(lock).then(() => true, () => false)).toBe(false)
    } finally {
      Object.defineProperty(process, "getuid", { value: getuid, configurable: true })
      await fs.rm(worktree, { recursive: true, force: true })
    }
  })

  test("a recent lock is left alone", async () => {
    const { worktree, lock } = await repositoryWithOldLock()
    try {
      await fs.utimes(lock, new Date(), new Date())
      await removeStaleIndexLock(worktree, "win32")
      expect(await fs.stat(lock).then(() => true, () => false)).toBe(true)
    } finally {
      await fs.rm(worktree, { recursive: true, force: true })
    }
  })
})
