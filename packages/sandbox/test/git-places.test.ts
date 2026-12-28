import { afterAll, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { gitRunsFrom } from "../src/git"

const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-places-")))
const home = path.join(root, "home")
const repo = path.join(root, "repo")
afterAll(() => rmSync(root, { recursive: true, force: true }))

function write(file: string, content = "") {
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, content)
}

write(path.join(home, ".gitconfig"), "[core]\n\thooksPath = global-hooks\n")
write(path.join(repo, ".git/config"), "[core]\n\thooksPath = .husky\n[include]\n\tpath = ../team.gitconfig\n")
// A git folder behind a symlink, and a symlink into a git folder.
write(path.join(root, "linked/meta/HEAD"))
mkdirSync(path.join(root, "linked/meta/objects"))
symlinkSync("meta", path.join(root, "linked/.git"))
symlinkSync(".git", path.join(repo, "innocent"))
symlinkSync(".git/hooks/post-checkout", path.join(repo, "dangling"))
// A bare repository.
write(path.join(root, "bare.git/HEAD"))
mkdirSync(path.join(root, "bare.git/objects"))

const protectedPlace = (file: string) => gitRunsFrom(path.join(root, file), home)

describe("gitRunsFrom", () => {
  test.each([
    "repo/.git",
    "repo/.git/config",
    "repo/.git/hooks/pre-commit",
    "new-project/.git/config",
    "repo/innocent/config",
    "repo/dangling",
    "linked/.git/config",
    "linked/meta/config",
    "linked/meta/hooks/pre-commit",
    "bare.git/config",
    "repo/.husky/pre-commit",
    "repo/team.gitconfig",
    "repo/global-hooks/pre-commit",
    "home/.gitconfig",
    "home/.config/git/config",
  ])("%s is protected", (file) => expect(protectedPlace(file)).toBe(true))

  test.each(["repo/src/config", "repo/hooks/use.ts", "repo/.gitignore", "repo/.git/info/exclude", "bare.git/notes"])(
    "%s is not",
    (file) => expect(protectedPlace(file)).toBe(false),
  )
})
