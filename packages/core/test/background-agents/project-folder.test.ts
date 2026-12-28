import { describe, expect, test } from "bun:test"
import path from "node:path"
import { inProject } from "../../src/background-agents/job"

const root = path.resolve("/work/project")

describe("the project folder of a job", () => {
  test("a folder whose name starts with two dots is inside the project", () => {
    expect(inProject({ cwd: path.join(root, "..cache"), worktree: null }, root)).toBe(true)
    expect(inProject({ cwd: path.join(root, "..cache", "deep"), worktree: null }, root)).toBe(true)
  })

  test("the parent folder and folders outside the project are not", () => {
    expect(inProject({ cwd: path.join(root, ".."), worktree: null }, root)).toBe(false)
    expect(inProject({ cwd: path.resolve("/work/other"), worktree: null }, root)).toBe(false)
    expect(inProject({ cwd: path.resolve("/work/project-2"), worktree: null }, root)).toBe(false)
  })
})
