import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import * as SkillInstall from "@yukioshi/core/skill/install"
import * as SkillRecord from "@yukioshi/core/skill/record"

// Only local folders are used as sources: no network and no git.
async function setup() {
  const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-record-")))
  const source = path.join(base, "demo")
  const root = path.join(base, "skills")
  const backupRoot = path.join(base, "data", "backups")
  await fs.mkdir(source, { recursive: true })
  await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: first\n---\nbody\n")
  await fs.mkdir(root, { recursive: true })
  const [outcome] = await SkillInstall.addMany({ sources: [source], root, backupRoot })
  expect(outcome?.status).toBe("installed")
  return { base, source, root, backupRoot, installed: path.join(root, "demo") }
}

async function exists(file: string) {
  return fs.lstat(file).then(
    () => true,
    () => false,
  )
}

describe("skill remove keeps what the user changed", () => {
  test("an unchanged install is deleted and nothing is backed up", async () => {
    const { base, root, backupRoot, installed } = await setup()
    try {
      expect(await SkillInstall.remove("demo", root, backupRoot)).toBeUndefined()
      expect(await exists(installed)).toBe(false)
      expect(await exists(backupRoot)).toBe(false)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("an edited file moves the whole folder to the backup and names the file", async () => {
    const { base, root, backupRoot, installed } = await setup()
    try {
      await fs.writeFile(path.join(installed, "SKILL.md"), "my own edit\n")
      const backup = await SkillInstall.remove("demo", root, backupRoot)
      expect(backup?.files).toEqual(["SKILL.md"])
      expect(backup?.path.startsWith(backupRoot + path.sep)).toBe(true)
      expect(await fs.readFile(path.join(backup!.path, "SKILL.md"), "utf8")).toBe("my own edit\n")
      expect(await exists(installed)).toBe(false)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("a folder with no record counts every file as the user's", async () => {
    const { base, root, backupRoot, installed } = await setup()
    try {
      await fs.rm(path.join(installed, SkillRecord.BASELINE))
      const backup = await SkillInstall.remove("demo", root, backupRoot)
      expect(backup?.files).toEqual(["SKILL.md"])
      expect(await exists(path.join(backup!.path, "SKILL.md"))).toBe(true)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("a symbolic link the user added is kept, and its target is never touched", async () => {
    const { base, root, backupRoot, installed } = await setup()
    try {
      const outside = path.join(base, "outside.txt")
      await fs.writeFile(outside, "not part of the skill\n")
      await fs.symlink(outside, path.join(installed, "link.md"))
      const backup = await SkillInstall.remove("demo", root, backupRoot)
      expect(backup?.files).toEqual(["link.md"])
      expect(await fs.readFile(outside, "utf8")).toBe("not part of the skill\n")
      expect((await fs.lstat(path.join(backup!.path, "link.md"))).isSymbolicLink()).toBe(true)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("a replace with force keeps the edits in the backup and installs the new copy", async () => {
    const { base, source, root, backupRoot, installed } = await setup()
    try {
      await fs.writeFile(path.join(installed, "SKILL.md"), "my own edit\n")
      await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: upstream\n---\n")
      const [outcome] = await SkillInstall.addMany({ sources: [source], root, backupRoot, force: true })
      expect(outcome?.status).toBe("installed")
      expect(outcome?.backup?.files).toEqual(["SKILL.md"])
      expect(await fs.readFile(path.join(outcome!.backup!.path, "SKILL.md"), "utf8")).toBe("my own edit\n")
      expect(await fs.readFile(path.join(installed, "SKILL.md"), "utf8")).toContain("upstream")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("a replace with force needs a backup folder when there is a copy to replace", async () => {
    const { base, source, root, installed } = await setup()
    try {
      await fs.writeFile(path.join(installed, "SKILL.md"), "my own edit\n")
      const [outcome] = await SkillInstall.addMany({ sources: [source], root, force: true })
      expect(outcome?.status).toBe("failed")
      expect(outcome?.reason).toContain("backup folder")
      expect(await fs.readFile(path.join(installed, "SKILL.md"), "utf8")).toBe("my own edit\n")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("backup names are unique and nothing is overwritten", async () => {
    const { base, backupRoot } = await setup()
    try {
      const folders = [path.join(base, "a"), path.join(base, "b")]
      for (const folder of folders) {
        await fs.mkdir(folder)
        await fs.writeFile(path.join(folder, "note.md"), folder + "\n")
      }
      const first = await SkillRecord.retire(folders[0]!, { backupRoot, baseline: undefined, label: "same" })
      const second = await SkillRecord.retire(folders[1]!, { backupRoot, baseline: undefined, label: "same" })
      expect(first?.path).not.toBe(second?.path)
      expect(await fs.readFile(path.join(first!.path, "note.md"), "utf8")).toBe(folders[0] + "\n")
      expect(await fs.readFile(path.join(second!.path, "note.md"), "utf8")).toBe(folders[1] + "\n")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })
})
