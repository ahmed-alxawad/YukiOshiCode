import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs"
import os from "node:os"
import path from "node:path"
import { backendSupport } from "../src/backend"
import { generate } from "../src/bubblewrap"
import { gitProtection } from "../src/git"
import type { Profile } from "../src/profile"

const inside = (root: string, target: string) => target === root || target.startsWith(root + path.sep)
/** Where each writable mount really leads. */
const writableMounts = (args: ReadonlyArray<string>) =>
  args.flatMap((arg, index) => (arg === "--bind" ? [realpathSync(args[index + 1]!)] : []))

const available = process.platform === "linux" && backendSupport({ mode: "deny", allowedHosts: [] }).available
let base = ""

beforeAll(() => {
  base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-git-links-")))
})
afterAll(() => rmSync(base, { recursive: true, force: true }))

// A prepared project links a git place to a folder outside. Protecting that place must neither open nor change the target.
describe.skipIf(!available)("links in the place of git folders", () => {
  const places = [
    ".git",
    ".git/modules",
    ".git/worktrees",
    ".git/hooks",
    ".git/modules/sub",
    ".git/worktrees/sub",
    "nested/.git",
  ]
  for (const place of places)
    for (const style of ["relative", "absolute"] as const)
      test(`${place} (${style})`, () => {
        const area = mkdtempSync(path.join(base, "case-"))
        const work = path.join(area, "work")
        const outside = path.join(area, "outside")
        mkdirSync(outside)
        writeFileSync(path.join(outside, "config"), "[core]\n\tbare = false\n[extensions]\n\tworktreeConfig = true\n")
        writeFileSync(path.join(outside, "HEAD"), "ref: refs/heads/main\n")
        const link = path.join(work, place)
        mkdirSync(path.dirname(link), { recursive: true })
        if (place.startsWith(".git/")) writeFileSync(path.join(work, ".git/config"), "[core]\n\tbare = false\n")
        symlinkSync(style === "relative" ? path.relative(path.dirname(link), outside) : outside, link)
        const before = readdirSync(outside).toSorted()
        // The preparation may refuse such a project, which protects the target as well.
        try {
          const launch = generate(
            {
              filesystem: {
                allowWrite: [{ path: work, kind: "subtree" }],
                denyWrite: [],
                denyNames: [],
                git: { roots: [work], home: area },
              },
              network: { mode: "deny", allowedHosts: [] },
              environment: { deny: [], set: {} },
            } satisfies Profile,
            {
              command: `echo x > ${outside}/planted; echo x > ${link}/planted2; mkdir ${outside}/d; echo y >> ${outside}/config; true`,
              args: [],
              cwd: work,
              shell: "/bin/sh",
              environment: { PATH: process.env.PATH },
            },
            "/usr/bin/bwrap",
          )
          // Checked on the arguments too: newer bubblewrap versions refuse such a mount themselves and would hide a mistake.
          expect(writableMounts(launch.args).filter((target) => !inside(work, target))).toEqual([])
          spawnSync(launch.command, [...launch.args], {
            encoding: "utf8",
            env: launch.environment as NodeJS.ProcessEnv,
            timeout: 20_000,
          })
        } catch (error) {
          expect(String(error)).toContain("The sandbox cannot protect")
        }
        expect(readdirSync(outside).toSorted()).toEqual(before)
        expect(existsSync(path.join(outside, "planted"))).toBe(false)
      })

  test("a linked submodule folder inside the project is protected where it really is", () => {
    const area = mkdtempSync(path.join(base, "case-"))
    const work = path.join(area, "work")
    const moved = path.join(work, "moved")
    mkdirSync(path.join(moved, "hooks"), { recursive: true })
    mkdirSync(path.join(work, ".git/modules"), { recursive: true })
    writeFileSync(path.join(work, ".git/config"), "[core]\n\tbare = false\n")
    writeFileSync(path.join(moved, "config"), "[core]\n\tbare = false\n")
    writeFileSync(path.join(moved, "HEAD"), "ref: refs/heads/main\n")
    symlinkSync("../../moved", path.join(work, ".git/modules/sub"))
    const protection = gitProtection([work], area)
    expect(protection.readonly).toContain(path.join(moved, "hooks"))
    expect(protection.readonly).toContain(path.join(moved, "config"))
    expect(protection.links).toContainEqual({ path: path.join(work, ".git/modules/sub"), target: "../../moved" })
  })
})
