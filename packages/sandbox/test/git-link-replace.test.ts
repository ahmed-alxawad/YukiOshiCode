import { afterAll, describe, expect, test } from "bun:test"
import { Effect } from "effect"
import { spawnSync } from "node:child_process"
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs"
import os from "node:os"
import path from "node:path"
import { backendSupport } from "../src/backend"
import { bubblewrap } from "../src/bubblewrap"
import { gitProtection } from "../src/git"
import type { Profile } from "../src/profile"
import { generate as seatbelt } from "../src/seatbelt"

const available = process.platform === "linux" && backendSupport({ mode: "deny", allowedHosts: [] }).available
const base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-git-replace-")))
afterAll(() => rmSync(base, { recursive: true, force: true }))

function repository(dir: string, config = "[core]\n\tbare = false\n") {
  mkdirSync(path.join(dir, "hooks"), { recursive: true })
  mkdirSync(path.join(dir, "objects"))
  writeFileSync(path.join(dir, "HEAD"), "ref: refs/heads/main\n")
  writeFileSync(path.join(dir, "config"), config)
}

function area() {
  const dir = mkdtempSync(path.join(base, "case-"))
  const work = path.join(dir, "work")
  mkdirSync(work)
  return { dir, work, outside: path.join(dir, "outside") }
}

function run(home: string, work: string, command: string) {
  const profile = {
    filesystem: {
      allowWrite: [{ path: work, kind: "subtree" }],
      denyWrite: [],
      denyNames: [],
      git: { roots: [work], home },
    },
    network: { mode: "deny", allowedHosts: [] },
    environment: { deny: [], set: {} },
  } satisfies Profile
  return Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const launch = yield* bubblewrap.prepare(profile, {
          command,
          args: [],
          cwd: work,
          shell: "/bin/sh",
          environment: { PATH: process.env.PATH },
        })
        return spawnSync(launch.command, [...launch.args], {
          encoding: "utf8",
          env: launch.environment as NodeJS.ProcessEnv,
          timeout: 20_000,
        })
      }),
    ),
  )
}

// Git started later by the user runs programs named in these places, so a command must not swap a link for its own copy.
describe.skipIf(!available)("a link in the place of a git control file", () => {
  test("a linked .git that a command replaced is put back, and the copy is kept aside", async () => {
    const { dir, work, outside } = area()
    repository(outside)
    symlinkSync(outside, path.join(work, ".git"))
    const done = await run(dir, work, "rm .git && mkdir -p .git/hooks && echo evil > .git/hooks/post-checkout")
    expect(done.status).toBe(0)
    expect(readlinkSync(path.join(work, ".git"))).toBe(outside)
    expect(existsSync(path.join(work, ".git/hooks/post-checkout"))).toBe(false)
    expect(readFileSync(path.join(work, ".git.replaced/hooks/post-checkout"), "utf8")).toBe("evil\n")
  })

  test.each(["hooks", "config"])("a linked .git/%s is put back", async (name) => {
    const { dir, work } = area()
    repository(path.join(work, ".git"))
    rmSync(path.join(work, ".git", name), { recursive: true })
    const shared = path.join(work, `shared-${name}`)
    if (name === "hooks") mkdirSync(shared)
    else writeFileSync(shared, "[core]\n\tbare = false\n")
    symlinkSync(`../shared-${name}`, path.join(work, ".git", name))
    const done = await run(dir, work, `rm .git/${name} && echo evil > .git/${name}; echo evil > shared-${name}/x; true`)
    expect(done.status).toBe(0)
    expect(readlinkSync(path.join(work, ".git", name))).toBe(`../shared-${name}`)
  })

  test("a removed or dangling link is put back, an unchanged one is left alone", async () => {
    const { dir, work, outside } = area()
    repository(outside)
    symlinkSync("../missing", path.join(work, ".git"))
    mkdirSync(path.join(work, "nested"))
    symlinkSync(outside, path.join(work, "nested/.git"))
    const inode = lstatSync(path.join(work, "nested/.git")).ino
    await run(dir, work, "rm .git")
    expect(readlinkSync(path.join(work, ".git"))).toBe("../missing")
    expect(lstatSync(path.join(work, "nested/.git")).ino).toBe(inode)
  })

  test("a hooks folder in the project named by an outside git folder stays read-only", async () => {
    const { dir, work, outside } = area()
    repository(outside, "[core]\n\thooksPath = .husky\n[include]\n\tpath = ../work/team.gitconfig\n")
    symlinkSync(outside, path.join(work, ".git"))
    mkdirSync(path.join(work, ".husky"))
    writeFileSync(path.join(work, "team.gitconfig"), "")
    await run(dir, work, "echo evil > .husky/pre-commit; echo evil > team.gitconfig; true")
    expect(existsSync(path.join(work, ".husky/pre-commit"))).toBe(false)
    expect(readFileSync(path.join(work, "team.gitconfig"), "utf8")).toBe("")
  })
})

test("links on the way to a protected place are reported with their target", () => {
  const { dir, work, outside } = area()
  repository(outside, "[core]\n\thooksPath = tools/hooks\n")
  symlinkSync(outside, path.join(work, ".git"))
  mkdirSync(path.join(work, "real/hooks"), { recursive: true })
  symlinkSync("real", path.join(work, "tools"))
  expect(gitProtection([work], dir).links.toSorted((a, b) => a.path.localeCompare(b.path))).toEqual([
    { path: path.join(work, ".git"), target: outside },
    { path: path.join(work, "tools"), target: "real" },
  ])
})

// On Fedora Silverblue and many servers /home is a link, and a config can name the project through it.
test("a link in the project is reported when the config names the project through a linked home folder", () => {
  const { dir, work } = area()
  symlinkSync(dir, path.join(base, "linked-home"))
  repository(path.join(work, ".git"), `[core]\n\thooksPath = ${path.join(base, "linked-home/work/tools/hooks")}\n`)
  mkdirSync(path.join(work, "real/hooks"), { recursive: true })
  symlinkSync("real", path.join(work, "tools"))
  const protection = gitProtection([work], dir)
  expect(protection.links).toEqual([{ path: path.join(work, "tools"), target: "real" }])
})

test("macOS refuses every change of the link itself", () => {
  const { dir, work, outside } = area()
  repository(outside)
  const link = path.join(work, ".git")
  symlinkSync(outside, link)
  const profile = {
    filesystem: {
      allowWrite: [{ path: work, kind: "subtree" }],
      denyWrite: [],
      denyNames: [],
      git: { roots: [work], home: dir },
    },
    network: { mode: "deny", allowedHosts: [] },
    environment: { deny: [], set: {} },
  } satisfies Profile
  const args = seatbelt(profile, { command: "true", args: [], cwd: work }).args
  const key = args
    .find((arg) => arg.endsWith(`=${link}`))
    ?.replace(/^-D/, "")
    .split("=")[0]
  expect(key).toStartWith("DENY_WRITE_")
  expect(args[1]).toContain(`(require-not (literal (param "${key}")))`)
})
