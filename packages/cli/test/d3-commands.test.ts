import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { renderHelp } from "./fixture/help"

const entry = path.resolve(import.meta.dir, "../src/index.ts")

async function run(args: string[], home: string, extra: Record<string, string> = {}) {
  const child = Bun.spawn([process.execPath, entry, ...args], {
    cwd: path.resolve(import.meta.dir, ".."),
    env: {
      ...process.env,
      HOME: home,
      XDG_DATA_HOME: path.join(home, "data"),
      XDG_CONFIG_HOME: path.join(home, "config"),
      XDG_CACHE_HOME: path.join(home, "cache"),
      XDG_STATE_HOME: path.join(home, "state"),
      ...extra,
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
}

async function withHome(fn: (home: string) => Promise<void>) {
  const home = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "d3-commands-")))
  try {
    await fn(home)
  } finally {
    await fs.rm(home, { recursive: true, force: true })
  }
}

describe("commands of the debug, agent, mcp and completion groups", () => {
  test("are registered in their help pages", async () => {
    const [debug, agent, mcp, completion, uninstall] = await Promise.all([
      renderHelp(["debug", "--help"]),
      renderHelp(["agent", "--help"]),
      renderHelp(["mcp", "--help"]),
      renderHelp(["completion", "--help"]),
      renderHelp(["uninstall", "--help"]),
    ])
    expect(debug.stdout).toContain("skill")
    expect(debug.stdout).toContain("List all available skills")
    expect(agent.stdout).toContain("create")
    expect(agent.stdout).toContain("show")
    expect(agent.stdout).toContain("list")
    expect(mcp.stdout).toContain("debug")
    expect(completion.stdout).toContain("Print a shell completion script")
    expect(uninstall.stdout).toContain("--keep-config")
    expect(uninstall.stdout).toContain("--keep-data")
  })

  test("completion prints a bash script and nothing else on stdout", async () => {
    await withHome(async (home) => {
      const result = await run(["completion", "bash"], home)
      expect(result.exitCode).toBe(0)
      expect(result.stdout).toContain("complete")
      expect(result.stdout).not.toContain("cli starting")
    })
  }, 90000)

  test("agent create writes a file that is never overwritten", async () => {
    await withHome(async (home) => {
      const env = { HOME: home }
      const first = await run(["agent", "create", "reviewer", "--description", "Reviews diffs"], home, env)
      expect(first.exitCode).toBe(0)
      const file = path.join(home, "config", "yukioshi", "agents", "reviewer.md")
      const text = await fs.readFile(file, "utf8")
      expect(text).toContain('description: "Reviews diffs"')
      expect(text).toContain("mode: subagent")

      await fs.writeFile(file, "kept", "utf8")
      const second = await run(["agent", "create", "reviewer"], home, env)
      expect(second.exitCode).toBe(1)
      expect(second.stderr).toContain("not overwritten")
      expect(await fs.readFile(file, "utf8")).toBe("kept")
    })
  }, 90000)

  test("a created agent is listed and shown by the running server", async () => {
    await withHome(async (home) => {
      const env = { HOME: home }
      const created = await run(["agent", "create", "reviewer", "--description", "Reviews diffs"], home, env)
      expect(created.exitCode).toBe(0)
      const listed = await run(["agent", "list", "--standalone"], home, env)
      expect(listed.exitCode).toBe(0)
      expect(listed.stdout).toContain("reviewer")
      expect(listed.stdout).toContain("Reviews diffs")
      const shown = await run(["agent", "show", "reviewer", "--standalone"], home, env)
      expect(shown.exitCode).toBe(0)
      expect(shown.stdout).toContain("name         reviewer")
      expect(shown.stdout).toContain("description  Reviews diffs")
      const debug = await run(["debug", "agent", "reviewer", "--standalone"], home, env)
      expect(debug.exitCode).toBe(0)
      expect(debug.stdout).toContain('"name": "reviewer"')
    })
  }, 300000)

  // A busy machine can take this long to start the plugins; agents from files come after them.
  test("the agent list waits for plugins that are slow to start", async () => {
    await withHome(async (home) => {
      const env = { HOME: home }
      const plugin = path.join(home, "config", "yukioshi", "plugins", "slow")
      await fs.mkdir(plugin, { recursive: true })
      await fs.writeFile(
        path.join(plugin, "index.ts"),
        'export default { id: "slow", setup: () => Bun.sleep(7000) }\n',
      )
      const created = await run(["agent", "create", "reviewer", "--description", "Reviews diffs"], home, env)
      expect(created.exitCode).toBe(0)
      const listed = await run(["agent", "list", "--standalone"], home, env)
      expect(listed.exitCode).toBe(0)
      expect(listed.stdout).toContain("reviewer")
    })
  }, 300000)

  test("debug skill, mcp debug, db path and debug info answer", async () => {
    await withHome(async (home) => {
      const env = { HOME: home }
      const skills = await run(["debug", "skill", "--standalone"], home, env)
      expect(skills.exitCode).toBe(0)
      expect(Array.isArray(JSON.parse(skills.stdout))).toBe(true)

      const missing = await run(["mcp", "debug", "no-such-server", "--standalone"], home, env)
      expect(missing.exitCode).toBe(1)
      expect(missing.stderr).toContain("MCP server not found: no-such-server")

      const dbPath = await run(["db", "path"], home, env)
      expect(dbPath.exitCode).toBe(0)
      expect(dbPath.stdout.trim()).toContain(path.join(home, "data"))

      const info = await run(["debug", "info"], home, env)
      expect(info.exitCode).toBe(0)
      expect(info.stdout.length).toBeGreaterThan(0)
    })
  }, 300000)

  test("agent create refuses names that could leave the agents folder", async () => {
    await withHome(async (home) => {
      const result = await run(["agent", "create", "../escape"], home, { HOME: home })
      expect(result.exitCode).toBe(1)
      expect(result.stderr).toContain("letters, digits")
    })
  }, 90000)

  test("uninstall with --keep-config and --keep-data only lists the kept folders in a dry run", async () => {
    await withHome(async (home) => {
      const config = path.join(home, "config", "yukioshi")
      const data = path.join(home, "data", "yukioshi")
      await fs.mkdir(config, { recursive: true })
      await fs.mkdir(data, { recursive: true })
      await fs.writeFile(path.join(config, "keep.json"), "{}", "utf8")
      await fs.writeFile(path.join(data, "keep.db"), "x", "utf8")
      const result = await run(["uninstall", "--dry-run", "--keep-config", "--keep-data"], home, { HOME: home })
      expect(result.exitCode).toBe(0)
      expect(result.stdout + result.stderr).toContain("Keeping configuration")
      expect(result.stdout + result.stderr).toContain("Keeping session data")
      expect(await fs.readFile(path.join(config, "keep.json"), "utf8")).toBe("{}")
      expect(await fs.readFile(path.join(data, "keep.db"), "utf8")).toBe("x")
    })
  }, 90000)
})
