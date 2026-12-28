import { describe, expect, test } from "bun:test"
import path from "path"
import { GitWriteGuard } from "@yukioshi/core/git-write-guard"
import { Global } from "@yukioshi/util/global"

const project = path.join(Global.Path.home, "work", "app")

describe("git write guard", () => {
  test("refuses the git config and hooks of a project", () => {
    expect(GitWriteGuard.refusal(path.join(project, ".git", "config"))).toMatch(/git runs programs/)
    expect(GitWriteGuard.refusal(path.join(project, ".git", "hooks", "pre-commit"))).toMatch(/git runs programs/)
  })

  test("allows ordinary project files", () => {
    expect(GitWriteGuard.refusal(path.join(project, "src", "index.ts"))).toBeUndefined()
  })
})
