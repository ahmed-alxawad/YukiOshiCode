import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import * as SkillInstall from "@yukioshi/core/skill/install"
import { updateSkill } from "../src/skill/update"
import { BASELINE, writeBaseline } from "../src/skill/tree"

// Only local folders are used as sources: no network and no git.
async function setup() {
  const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-update-")))
  const source = path.join(base, "demo")
  const root = path.join(base, "skills")
  await fs.mkdir(source, { recursive: true })
  await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: first\n---\nbody\n")
  await fs.mkdir(root, { recursive: true })
  const [outcome] = await SkillInstall.addMany({ sources: [source], root })
  expect(outcome?.status).toBe("installed")
  await writeBaseline(path.join(root, "demo"))
  return { base, source, root, installed: path.join(root, "demo") }
}

describe("yukioshi skill update", () => {
  test("reports up to date, then applies upstream changes", async () => {
    const { base, source, root } = await setup()
    try {
      expect(await updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })).toEqual({ status: "up-to-date", name: "demo" })
      await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: second\n---\nbody\n")
      await fs.writeFile(path.join(source, "extra.md"), "new\n")
      const result = await updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })
      expect(result).toEqual({ status: "updated", name: "demo", changed: ["SKILL.md", "extra.md"] })
      expect(await fs.readFile(path.join(root, "demo", "SKILL.md"), "utf8")).toContain("second")
      // The metadata and baseline files are kept, and the new copy becomes the baseline.
      expect(await fs.stat(path.join(root, "demo", SkillInstall.META))).toBeDefined()
      expect(await fs.stat(path.join(root, "demo", BASELINE))).toBeDefined()
      expect(await updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })).toEqual({ status: "up-to-date", name: "demo" })
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 30000)

  test("never overwrites local edits without force", async () => {
    const { base, source, root, installed } = await setup()
    try {
      await fs.writeFile(path.join(installed, "SKILL.md"), "my own edit\n")
      await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: upstream\n---\n")
      await expect(updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })).rejects.toThrow("local edits: SKILL.md")
      expect(await fs.readFile(path.join(installed, "SKILL.md"), "utf8")).toBe("my own edit\n")
      const forced = await updateSkill({ name: "demo", root, force: true, backupRoot: path.join(base, "backups") })
      expect(forced.status).toBe("updated")
      expect(await fs.readFile(path.join(installed, "SKILL.md"), "utf8")).toContain("upstream")
      // The edit is kept in the backup folder, not deleted with the old copy.
      if (forced.status !== "updated" || !forced.backup) throw new Error("expected a backup")
      expect(forced.backup.files).toEqual(["SKILL.md"])
      expect(await fs.readFile(path.join(forced.backup.path, "SKILL.md"), "utf8")).toBe("my own edit\n")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 30000)

  test("refuses a folder with no baseline unless forced", async () => {
    const { base, source, root, installed } = await setup()
    try {
      await fs.rm(path.join(installed, BASELINE))
      await fs.writeFile(path.join(source, "extra.md"), "new\n")
      await expect(updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })).rejects.toThrow("installed before update tracking")
      expect(await fs.stat(path.join(installed, "extra.md")).catch(() => undefined)).toBeUndefined()
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 30000)

  test("unknown names fail and a failed fetch leaves the installed copy alone", async () => {
    const { base, source, root, installed } = await setup()
    try {
      await expect(updateSkill({ name: "missing", root, backupRoot: path.join(base, "backups") })).rejects.toThrow("No installed skill source named")
      await fs.rm(source, { recursive: true, force: true })
      await expect(updateSkill({ name: "demo", root, backupRoot: path.join(base, "backups") })).rejects.toThrow("Could not fetch")
      expect(await fs.readFile(path.join(installed, "SKILL.md"), "utf8")).toContain("first")
      expect((await fs.readdir(root)).filter((name) => name.startsWith(".update-"))).toEqual([])
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 30000)

  test("keeps the user's edited copy when the new copy's record cannot be written", async () => {
    const { base, root, installed } = await setup()
    try {
      await fs.writeFile(path.join(installed, "SKILL.md"), "---\nname: demo\n---\nmy own edit\n")
      // The fetched copy has a folder where the record file must go, so writing the record fails after the swap.
      const add = async (input: Parameters<typeof SkillInstall.addMany>[0]) => {
        const dir = path.join(input.root, input.name!)
        await fs.mkdir(path.join(dir, BASELINE), { recursive: true })
        await fs.writeFile(path.join(dir, "SKILL.md"), "---\nname: demo\n---\nupstream\n")
        await fs.writeFile(path.join(dir, SkillInstall.META), "{}\n")
        return [{ source: "fake", name: "demo", status: "installed" as const, skills: ["demo"] }]
      }
      await expect(
        updateSkill({ name: "demo", root, force: true, backupRoot: path.join(base, "backups"), add: add as typeof SkillInstall.addMany }),
      ).rejects.toThrow()
      // The user's edit must still exist somewhere under the test folder, not be deleted with the temporary folder.
      const kept = await Bun.$`grep -rl "my own edit" ${base}`.nothrow().quiet().text()
      expect(kept.trim()).not.toBe("")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 30000)
})
