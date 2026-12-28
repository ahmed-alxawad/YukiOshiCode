import { describe, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"

describe("completion command", () => {
  // Each shell's script must name the subcommands, not only the root flags (they were missing before).
  test("bash, zsh and fish scripts list the subcommands", async () => {
    for (const shell of ["bash", "zsh", "fish"]) {
      const result = await cli(["completion", shell])
      expect(result.exitCode).toBe(0)
      expect(result.stdout).toContain("upgrade")
      expect(result.stdout).toContain("changelog")
      expect(result.stdout).not.toContain("cli starting")
    }
  }, 120000)
})

async function cli(args: string[]) {
  const root = await mkdtemp(path.join(os.tmpdir(), "opencode-completion-"))
  try {
    const child = Bun.spawn([process.execPath, path.join(import.meta.dir, "../src/index.ts"), ...args], {
      cwd: path.join(import.meta.dir, ".."),
      env: {
        ...process.env,
        HOME: root,
        YUKIOSHI_TEST_HOME: root,
        XDG_DATA_HOME: path.join(root, "data"),
        XDG_CONFIG_HOME: path.join(root, "config"),
        XDG_CACHE_HOME: path.join(root, "cache"),
        XDG_STATE_HOME: path.join(root, "state"),
        YUKIOSHI_DISABLE_AUTOUPDATE: "1",
      },
      stdout: "pipe",
      stderr: "pipe",
    })
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ])
    return { stdout, stderr, exitCode }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}
