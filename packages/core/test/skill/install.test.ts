import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import * as SkillInstall from "@yukioshi/core/skill/install"

let dir: string

beforeEach(async () => {
  dir = await fs.mkdtemp(path.join(os.tmpdir(), "skill-install-"))
})

afterEach(async () => {
  await fs.rm(dir, { recursive: true, force: true })
})

async function folderSource(name: string) {
  const source = path.join(dir, name)
  await fs.mkdir(path.join(source, "helpers"), { recursive: true })
  await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: review\n---\nReview code.\n")
  await fs.writeFile(path.join(source, "helpers", "notes.md"), "notes\n")
  return source
}

describe("skill install", () => {
  test("derives the folder name from a git URL", () => {
    expect(SkillInstall.nameFromUrl("https://example.com/team/skills-repo.git")).toBe("skills-repo")
    expect(SkillInstall.nameFromUrl("git@example.com:team/skills-repo/")).toBe("skills-repo")
  })

  test("refuses file:// and option-like git URLs", () => {
    expect(() => SkillInstall.validateGitUrl("file:///etc")).toThrow("file://")
    expect(() => SkillInstall.validateGitUrl("--upload-pack=touch x")).toThrow("Not a git URL")
    expect(SkillInstall.validateGitUrl("https://example.com/a.git")).toBe("https://example.com/a.git")
  })

  test("rejects archive entries that escape, and links", () => {
    expect(() => SkillInstall.checkArchiveListing([{ type: "-", size: 1, name: "../evil" }])).toThrow("escapes")
    expect(() => SkillInstall.checkArchiveListing([{ type: "l", size: 0, name: "link" }])).toThrow("link")
    expect(() => SkillInstall.checkArchiveListing([{ type: "-", size: 1, name: "SKILL.md" }])).not.toThrow()
  })

  test("installs a folder, lists it, and removes only what it installed", async () => {
    const source = await folderSource("review")
    const root = path.join(dir, "skills")
    const [outcome] = await SkillInstall.addMany({ sources: [source], root })
    expect(outcome?.status).toBe("installed")
    expect(outcome?.skills).toEqual(["review"])
    expect(await fs.readFile(path.join(root, "review", "helpers", "notes.md"), "utf8")).toBe("notes\n")

    const listed = await SkillInstall.list(root)
    expect(listed.map((item) => item.name)).toEqual(["review"])

    await SkillInstall.remove("review", root, path.join(dir, "backups"))
    expect(await SkillInstall.list(root)).toEqual([])
  })

  test("never overwrites a folder the user wrote by hand", async () => {
    const source = await folderSource("review")
    const root = path.join(dir, "skills")
    await fs.mkdir(path.join(root, "review"), { recursive: true })
    await fs.writeFile(path.join(root, "review", "SKILL.md"), "mine\n")
    const [outcome] = await SkillInstall.addMany({ sources: [source], root })
    expect(outcome?.status).toBe("failed")
    expect(outcome?.reason).toContain("did not install")
    expect(await fs.readFile(path.join(root, "review", "SKILL.md"), "utf8")).toBe("mine\n")
    await expect(SkillInstall.remove("review", root, path.join(dir, "backups"))).rejects.toThrow("No installed skill source")
  })

  test("drops symlinks from an installed folder", async () => {
    const source = await folderSource("review")
    await fs.symlink("/etc/hosts", path.join(source, "hosts-link"))
    const root = path.join(dir, "skills")
    const [outcome] = await SkillInstall.addMany({ sources: [source], root })
    expect(outcome?.status).toBe("installed")
    const installed = path.join(root, "review")
    await expect(fs.lstat(path.join(installed, "hosts-link"))).rejects.toThrow()
  })
})
