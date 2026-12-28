import { afterAll, beforeAll, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { gitProtection } from "../src/git"

let base = ""

beforeAll(() => {
  // The native form also spells out the short names of Windows (RUNNER~1), as the sandbox does.
  base = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "yk-git-config-")))
})
afterAll(() => rmSync(base, { recursive: true, force: true }))

// A .git folder with no config file: a command must not be able to create one, because git reads it outside the sandbox.
test("a git folder without a config file keeps its config and hooks from being created", () => {
  const project = path.join(base, "project")
  const git = path.join(project, ".git")
  mkdirSync(path.join(git, "objects"), { recursive: true })
  writeFileSync(path.join(git, "HEAD"), "ref: refs/heads/main\n")

  const protection = gitProtection([project], path.join(base, "home"))

  expect(protection.absent).toContain(path.join(git, "config"))
  expect(protection.absent).toContain(path.join(git, "hooks"))
})
