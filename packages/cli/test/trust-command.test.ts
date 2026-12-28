import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import os from "node:os"

// Started outside the package, Bun does not find the package's preload by itself.
const preload = Bun.resolveSync("@opentui/solid/preload", path.resolve(import.meta.dir, ".."))

async function cli(env: Record<string, string>, cwd: string, ...args: string[]) {
  const child = Bun.spawn([process.execPath, "--preload", preload, path.resolve(import.meta.dir, "../src/index.ts"), "trust", ...args], {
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

describe("yukioshi trust", () => {
  test("trusts the folder it is run in, or the one it is given", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "trust-command-")))
    const project = path.join(base, "project")
    await fs.mkdir(project)
    const env = { HOME: base, XDG_STATE_HOME: path.join(base, "state") }
    try {
      const here = await cli(env, project)
      expect(here.output).toContain(`Trusted ${project}`)
      expect(here.code).toBe(0)
      const given = await cli(env, base, project, "--status")
      expect(given.output).toContain(`${project} is trusted`)
      expect((await cli(env, base, project, "--revoke")).output).toContain(`Removed trust for ${project}`)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  }, 90000)
})
