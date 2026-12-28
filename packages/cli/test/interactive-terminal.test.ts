import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"

// The interface needs a terminal. Without one it must fail at once with plain text, before a background service starts.
describe.concurrent("interactive commands without a terminal", () => {
  test("bare command fails at once with a message that names yukioshi run", async () => {
    const result = await cli([])

    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain("needs an interactive terminal")
    expect(result.stderr).toContain("yukioshi run")
    expect(result.stdout).toBe("")
    expect(result.stderr).not.toContain("\x1b")
    expect(result.stderr).not.toContain("Starting background server")
  }, 30_000)

  test("attach fails at once with the same message", async () => {
    const result = await cli(["attach", "http://127.0.0.1:9"])

    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain("needs an interactive terminal")
    expect(result.stdout).toBe("")
    expect(result.stderr).not.toContain("\x1b")
  }, 30_000)

  test("pr fails before it checks out anything", async () => {
    const result = await cli(["pr", "1"])

    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain("needs an interactive terminal")
    expect(result.stdout).not.toContain("Fetching and checking out")
    expect(result.stderr).not.toContain("\x1b")
  }, 30_000)

  test("mini without a terminal on stdout fails in plain text", async () => {
    const result = await cli(["mini"])

    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain("yukioshi mini requires a TTY stdout")
    expect(result.stderr).not.toContain("\x1b")
  }, 30_000)
})

async function cli(args: string[]) {
  const home = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-tty-"))
  try {
    const env = {
      ...process.env,
      HOME: home,
      XDG_CONFIG_HOME: path.join(home, "c"),
      XDG_DATA_HOME: path.join(home, "d"),
      XDG_STATE_HOME: path.join(home, "s"),
      XDG_CACHE_HOME: path.join(home, "k"),
    }
    const child = Bun.spawn([process.execPath, "run", path.join(import.meta.dir, "../src/index.ts"), ...args], {
      cwd: path.join(import.meta.dir, ".."),
      env,
      stdin: "ignore",
      stdout: "pipe",
      stderr: "pipe",
    })
    const timer = setTimeout(() => child.kill(), 25_000)
    try {
      const [stdout, stderr, exitCode] = await Promise.all([
        new Response(child.stdout).text(),
        new Response(child.stderr).text(),
        child.exited,
      ])
      return { stdout, stderr, exitCode }
    } finally {
      clearTimeout(timer)
    }
  } finally {
    await fs.rm(home, { recursive: true, force: true })
  }
}
