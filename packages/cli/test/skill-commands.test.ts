import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"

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

describe("yukioshi skill update, doctor and hooks list", () => {
  test("installs from a local folder, updates it, reports its cost and lists hooks", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-commands-")))
    const source = path.join(base, "demo")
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
      await fs.mkdir(source, { recursive: true })
      await fs.mkdir(project, { recursive: true })
      await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: Demo skill\n---\nbody\n")

      const added = await cli(env, project, "skill", "add", source)
      expect(added.output).toContain("1 installed")
      expect(await fs.stat(path.join(config, "skills", "demo", ".yukioshi-skill-baseline.json"))).toBeDefined()

      const upToDate = await cli(env, project, "skill", "update", "demo")
      expect(upToDate.output).toContain("demo is already up to date.")
      expect(upToDate.code).toBe(0)

      await fs.writeFile(path.join(source, "SKILL.md"), "---\nname: demo\ndescription: Demo skill, newer\n---\nbody\n")
      const updated = await cli(env, project, "skill", "update", "demo")
      expect(updated.output).toContain("Updated demo: 1 file(s) changed.")

      const doctor = await cli(env, project, "skill", "doctor")
      expect(doctor.output).toContain("demo")
      expect(doctor.output).toContain("1 skill(s), about")

      const hooks = await cli(env, project, "hooks", "list")
      expect(hooks.output).toContain("No hooks configured.")
      expect(hooks.code).toBe(0)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 120000)
})
