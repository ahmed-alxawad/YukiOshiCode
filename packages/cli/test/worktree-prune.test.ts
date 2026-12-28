import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { decidePrune, gatherPruneFacts, planPrune } from "../src/worktree-prune"
import { oneLine } from "../src/support/terminal"

// Windows file names cannot hold control characters, so the folder name is plain there; the escaping is tested directly below.
const EVIL = process.platform === "win32" ? "evilname" : "evil\x1b[2Jname"

const clean = { name: "a", branch: "yukioshi/a", changedLines: 0, ignoredLines: 0, commitsNotOnCurrent: 0 }

describe("decidePrune", () => {
  test("removes a clean YukiOshi worktree whose commits are all on the current branch", () => {
    expect(decidePrune(clean)).toEqual({ remove: true })
  })

  test("keeps a detached worktree, a branch YukiOshi did not make, and any work", () => {
    expect(decidePrune({ ...clean, branch: undefined })).toMatchObject({ remove: false })
    expect(decidePrune({ ...clean, branch: "feature/x" })).toMatchObject({ remove: false })
    expect(decidePrune({ ...clean, changedLines: 1 })).toMatchObject({ remove: false })
    expect(decidePrune({ ...clean, ignoredLines: 1 })).toMatchObject({ remove: false })
    expect(decidePrune({ ...clean, commitsNotOnCurrent: 2 })).toMatchObject({ remove: false })
  })

  test("keeps when git could not tell (unknown counts are work)", () => {
    expect(decidePrune({ ...clean, commitsNotOnCurrent: Number.POSITIVE_INFINITY })).toMatchObject({ remove: false })
    expect(decidePrune({ ...clean, changedLines: Number.POSITIVE_INFINITY })).toMatchObject({ remove: false })
  })
})

describe("gatherPruneFacts with real git repositories", () => {
  let root = ""
  const git = (cwd: string, ...args: string[]) =>
    execFileSync("git", ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", ...args], {
      cwd,
      env: { ...process.env, HOME: root, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
      stdio: "pipe",
    }).toString()

  beforeAll(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), "yukioshi-prune-"))
    const main = path.join(root, "main")
    fs.mkdirSync(main)
    git(main, "init", "-q", "-b", "main")
    fs.writeFileSync(path.join(main, "a.txt"), "one\n")
    git(main, "add", "a.txt")
    git(main, "commit", "-q", "-m", "init")
    git(main, "worktree", "add", "-q", "-b", "yukioshi/done", path.join(root, "done"))
    git(main, "worktree", "add", "-q", "-b", "yukioshi/ahead", path.join(root, "ahead"))
    git(main, "worktree", "add", "-q", "-b", "other/topic", path.join(root, "other"))
    fs.writeFileSync(path.join(root, "ahead", "b.txt"), "two\n")
    git(path.join(root, "ahead"), "add", "b.txt")
    git(path.join(root, "ahead"), "commit", "-q", "-m", "work")
    fs.writeFileSync(path.join(root, "other", "untracked.txt"), "x\n")
  })

  afterAll(() => {
    fs.rmSync(root, { recursive: true, force: true })
  })

  test("a clean, merged YukiOshi worktree is removable", async () => {
    const facts = await gatherPruneFacts({ name: "done", directory: path.join(root, "done"), current: path.join(root, "main") })
    expect(decidePrune(facts)).toEqual({ remove: true })
  })

  test.skipIf(process.platform === "win32")("reading the facts does not run the repository's file-system monitor", async () => {
    const marker = path.join(root, "monitor-ran")
    const monitor = path.join(root, "monitor.sh")
    fs.writeFileSync(monitor, `#!/bin/sh\ntouch '${marker}'\n`, { mode: 0o755 })
    git(path.join(root, "main"), "config", "core.fsmonitor", monitor)
    try {
      await gatherPruneFacts({ name: "done", directory: path.join(root, "done"), current: path.join(root, "main") })
      expect(fs.existsSync(marker)).toBe(false)
    } finally {
      git(path.join(root, "main"), "config", "--unset", "core.fsmonitor")
    }
  })

  test("a worktree with a commit its current branch lacks is kept", async () => {
    const facts = await gatherPruneFacts({ name: "ahead", directory: path.join(root, "ahead"), current: path.join(root, "main") })
    expect(facts.commitsNotOnCurrent).toBe(1)
    expect(decidePrune(facts)).toMatchObject({ remove: false })
  })

  test("an untracked file keeps a worktree, even on a branch YukiOshi did not make", async () => {
    const facts = await gatherPruneFacts({ name: "other", directory: path.join(root, "other"), current: path.join(root, "main") })
    expect(facts.changedLines).toBeGreaterThan(0)
    expect(decidePrune(facts)).toMatchObject({ remove: false })
  })
})

describe("planPrune keeps the folder it runs in and prints safe names", () => {
  let root = ""
  const git = (cwd: string, ...args: string[]) =>
    execFileSync("git", ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", ...args], {
      cwd,
      env: { ...process.env, HOME: root, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
      stdio: "pipe",
    }).toString()

  beforeAll(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), "yukioshi-plan-"))
    const main = path.join(root, "main")
    fs.mkdirSync(main)
    git(main, "init", "-q", "-b", "main")
    fs.writeFileSync(path.join(main, "a.txt"), "one\n")
    git(main, "add", "a.txt")
    git(main, "commit", "-q", "-m", "init")
    git(main, "worktree", "add", "-q", "-b", "yukioshi/done", path.join(root, "done"))
    git(main, "worktree", "add", "-q", "-b", "yukioshi/evil", path.join(root, EVIL))
  })

  afterAll(() => {
    fs.rmSync(root, { recursive: true, force: true })
  })

  test("the worktree the command runs in is never a candidate, even when clean and merged", async () => {
    const done = path.join(root, "done")
    const plan = await planPrune({ root, busy: [], items: [{ directory: path.join(root, "main") }, { directory: done }], cwd: done })
    expect(plan.candidates.map((item) => item.directory)).not.toContain(done)
  })

  test("a clean, merged worktree from another folder is still a candidate", async () => {
    const plan = await planPrune({ root, busy: [], items: [{ directory: path.join(root, "done") }], cwd: path.join(root, "main") })
    expect(plan.candidates.map((item) => item.name)).toEqual(["done"])
  })

  test("a symlink to the folder the command runs in is not a candidate", async () => {
    const link = path.join(root, "done-link")
    fs.symlinkSync(path.join(root, "done"), link)
    const plan = await planPrune({ root, busy: [], items: [{ directory: link }], cwd: path.join(root, "done") })
    expect(plan.candidates).toEqual([])
  })

  const done = () => path.join(root, "done")
  const plan = (input: { root?: string; busy?: string[] | "unknown" } = {}) =>
    planPrune({
      items: [{ directory: done() }],
      cwd: path.join(root, "main"),
      root: input.root ?? root,
      busy: input.busy ?? [],
    })

  test("a worktree outside YukiOshi's own folder is kept, whatever its branch is called", async () => {
    const result = await plan({ root: path.join(root, "elsewhere") })
    expect(result.candidates).toEqual([])
    expect(result.kept[0]).toContain("did not make it")
  })

  test("a running session, an unanswering server or a process in the worktree keeps it", async () => {
    expect((await plan({ busy: [done()] })).candidates).toEqual([])
    expect((await plan({ busy: "unknown" })).candidates).toEqual([])
    const child = Bun.spawn(["sleep", "30"], { cwd: done() })
    try {
      if (process.platform === "linux") expect((await plan()).kept[0]).toContain("running in it")
    } finally {
      child.kill()
      await child.exited
    }
    expect((await plan()).candidates).toHaveLength(1)
  })

  test("a locked worktree is kept and hidden untracked files count", async () => {
    git(path.join(root, "main"), "worktree", "lock", done())
    expect((await plan()).kept[0]).toContain("locked")
    git(path.join(root, "main"), "worktree", "unlock", done())
    git(path.join(root, "main"), "config", "status.showUntrackedFiles", "no")
    fs.writeFileSync(path.join(done(), "new.txt"), "x\n")
    expect((await plan()).kept[0]).toContain("untracked")
    fs.rmSync(path.join(done(), "new.txt"))
    git(path.join(root, "main"), "config", "--unset", "status.showUntrackedFiles")
  })

  test("control characters are written as escapes in printed names", () => {
    expect(oneLine("evil\x1b[2Jname")).not.toMatch(/[\u0000-\u001f\u007f-\u009f]/)
    expect(oneLine("evil\x1b[2Jname")).toContain("\\x1b")
  })

  test("control characters are removed from printed names", async () => {
    const plan = await planPrune({ root, busy: [], items: [{ directory: path.join(root, EVIL) }], cwd: path.join(root, "main") })
    expect(plan.candidates.map((item) => item.name)).toEqual([expect.not.stringContaining("\x1b")])
  })
})
