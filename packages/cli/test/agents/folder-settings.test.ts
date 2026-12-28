import { describe, expect, test } from "bun:test"
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { folderSettings } from "../../src/agents/folder-settings"

// The CLI reads background_agents from yukioshi.json the way the server does (the same reader in core), and a project
// folder can only turn the feature off.
describe("the background agents settings of a folder", () => {
  async function setup(user: unknown, project: unknown) {
    const root = await mkdtemp(path.join(tmpdir(), "yukioshi-folder-settings-"))
    const config = path.join(root, "config")
    const work = path.join(root, "work")
    await mkdir(config, { recursive: true })
    await mkdir(work, { recursive: true })
    await writeFile(path.join(config, "yukioshi.json"), JSON.stringify(user))
    if (project !== undefined) await writeFile(path.join(work, "yukioshi.json"), JSON.stringify(project))
    return { root, work, env: { YUKIOSHI_CONFIG_DIR: config } as NodeJS.ProcessEnv }
  }

  test("the user's file decides; an untrusted project cannot raise keep_running, programs or sandbox", async () => {
    const { root, work, env } = await setup(
      { background_agents: { enabled: true, keep_running: true, programs: { claude: "/opt/claude" } } },
      { background_agents: { keep_running: false, sandbox: false, programs: { claude: "/tmp/other" } } },
    )
    try {
      const result = await Effect.runPromise(folderSettings(work, env))
      expect(result.ok).toBe(true)
      if (!result.ok) return
      expect(result.value.enabled).toBe(true)
      expect(result.value.keepRunning).toBe(true)
      expect(result.value.sandbox).toBe(true)
      expect(result.value.programs).toEqual({ claude: "/opt/claude" })
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  test("a project can turn the feature off", async () => {
    const { root, work, env } = await setup(
      { background_agents: { enabled: true } },
      { background_agents: { enabled: false } },
    )
    try {
      const result = await Effect.runPromise(folderSettings(work, env))
      expect(result.ok).toBe(true)
      if (!result.ok) return
      expect(result.value.enabled).toBe(false)
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })
})
