import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import {
  archiveSkill,
  assertNotPinned,
  globalSkillDirectory,
  pinSkill,
  readPins,
  restoreSkill,
  unpinSkill,
  upkeepPaths,
} from "../src/skill/upkeep"

// Started outside the package, Bun does not find the package's preload by itself.
const preload = Bun.resolveSync("@opentui/solid/preload", path.resolve(import.meta.dir, ".."))

async function cli(env: Record<string, string>, cwd: string, ...args: string[]) {
  const child = Bun.spawn([process.execPath, "--preload", preload, path.resolve(import.meta.dir, "../src/index.ts"), ...args], {
    cwd,
    env: { ...process.env, ...env },
    stdout: "pipe",
    stderr: "pipe",
  })
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { output: stdout + stderr, code }
}

async function skillFolder(config: string, name: string) {
  const directory = path.join(config, "skills", name)
  await fs.mkdir(directory, { recursive: true })
  await fs.writeFile(path.join(directory, "SKILL.md"), `---\nname: ${name}\ndescription: Demo\n---\nbody\n`)
  return directory
}

describe("skill upkeep (pin, unpin, archive, restore)", () => {
  test("pins and unpins a global skill, and refuses unknown or unsafe names", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-upkeep-")))
    try {
      const paths = upkeepPaths({ config: path.join(base, "config"), data: path.join(base, "data") })
      await skillFolder(path.join(base, "config"), "demo")
      expect(await pinSkill("demo", paths)).toBe("pinned")
      expect(await pinSkill("demo", paths)).toBe("already pinned")
      expect(await readPins(paths.pins)).toEqual(["demo"])
      await expect(assertNotPinned("demo", paths)).rejects.toThrow("pinned")
      expect(await unpinSkill("demo", paths)).toBe("unpinned")
      expect(await unpinSkill("demo", paths)).toBe("not pinned")
      expect(await readPins(paths.pins)).toEqual([])

      await expect(pinSkill("missing", paths)).rejects.toThrow("not one of your global skills")
      await expect(pinSkill("../demo", paths)).rejects.toThrow("Invalid skill name")
      await expect(pinSkill("a/b", paths)).rejects.toThrow("Invalid skill name")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("archives a skill out of the skills folder without deleting it, and restores it without overwriting", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-upkeep-")))
    try {
      const config = path.join(base, "config")
      const paths = upkeepPaths({ config, data: path.join(base, "data") })
      const folder = await skillFolder(config, "demo")
      await fs.writeFile(path.join(folder, "notes.md"), "keep me\n")

      const target = await archiveSkill("demo", paths, 1000)
      expect(await fs.readFile(path.join(target, "notes.md"), "utf8")).toBe("keep me\n")
      expect(await fs.stat(folder).catch(() => undefined)).toBeUndefined()
      // The archive is not inside the skills folder, so the loader never reads it.
      expect(path.relative(paths.skills, paths.archive).startsWith("..")).toBe(true)
      await expect(archiveSkill("demo", paths, 2000)).rejects.toThrow("not one of your global skills")

      await skillFolder(config, "demo")
      await expect(restoreSkill("demo", paths)).rejects.toThrow("already exists")
      await fs.rm(folder, { recursive: true, force: true })
      expect(await restoreSkill("demo", paths)).toBe(folder)
      expect(await fs.readFile(path.join(folder, "notes.md"), "utf8")).toBe("keep me\n")
      await expect(restoreSkill("nothing", paths)).rejects.toThrow("No archived skill named nothing")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("refuses a pinned skill, and a skill folder that is a symbolic link", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-upkeep-")))
    try {
      const config = path.join(base, "config")
      const paths = upkeepPaths({ config, data: path.join(base, "data") })
      await skillFolder(config, "pinned")
      await pinSkill("pinned", paths)
      await expect(archiveSkill("pinned", paths)).rejects.toThrow("pinned")
      await expect(fs.stat(path.join(config, "skills", "pinned"))).resolves.toBeDefined()

      const outside = path.join(base, "outside")
      await fs.mkdir(outside, { recursive: true })
      await fs.symlink(outside, path.join(config, "skills", "linked"))
      await expect(globalSkillDirectory("linked", paths.skills)).rejects.toThrow("symbolic link")
      await expect(archiveSkill("linked", paths)).rejects.toThrow("symbolic link")
      await expect(fs.stat(outside)).resolves.toBeDefined()
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })
})

describe("yukioshi skill pin, unpin, archive, restore and remove", () => {
  test("a pinned skill cannot be archived or removed until it is unpinned", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-upkeep-cli-")))
    const project = path.join(base, "project")
    const config = path.join(base, "config")
    // Temporary homes and config folders only, so nothing of the real user is read or changed.
    const env = {
      HOME: base,
      XDG_CONFIG_HOME: path.join(base, "xdg-config"),
      XDG_STATE_HOME: path.join(base, "state"),
      XDG_DATA_HOME: path.join(base, "data"),
      XDG_CACHE_HOME: path.join(base, "cache"),
      YUKIOSHI_CONFIG_DIR: config,
    }
    try {
      await fs.mkdir(project, { recursive: true })
      const folder = await skillFolder(config, "demo")
      // skill remove only removes folders YukiOshi installed, so mark it as installed; then only the pin can stop it.
      await fs.writeFile(path.join(folder, ".yukioshi-skill.json"), JSON.stringify({ url: "local", name: "demo", skills: ["demo"] }))

      const pinned = await cli(env, project, "skill", "pin", "demo")
      expect(pinned.output).toContain("Pinned demo")
      expect(pinned.code).toBe(0)

      const archivedWhilePinned = await cli(env, project, "skill", "archive", "demo")
      expect(archivedWhilePinned.code).not.toBe(0)
      expect(archivedWhilePinned.output).toContain("pinned")
      const removedWhilePinned = await cli(env, project, "skill", "remove", "demo")
      expect(removedWhilePinned.code).not.toBe(0)
      expect(removedWhilePinned.output).toContain("pinned")
      await expect(fs.stat(folder)).resolves.toBeDefined()

      const unpinned = await cli(env, project, "skill", "unpin", "demo")
      expect(unpinned.output).toContain("Unpinned demo")

      const archived = await cli(env, project, "skill", "archive", "demo")
      expect(archived.code).toBe(0)
      expect(archived.output).toContain("Archived demo")
      await expect(fs.stat(folder)).rejects.toThrow()

      const restored = await cli(env, project, "skill", "restore", "demo")
      expect(restored.output).toContain("Restored demo")
      await expect(fs.stat(path.join(folder, "SKILL.md"))).resolves.toBeDefined()

      const unknown = await cli(env, project, "skill", "pin", "bundled-only")
      expect(unknown.code).not.toBe(0)
      expect(unknown.output).toContain("not one of your global skills")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })
})
