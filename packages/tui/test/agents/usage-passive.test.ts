import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { socketRoot } from "../../../core/test/fixture/tmpdir"
import { existsSync, mkdtempSync, rmSync } from "node:fs"
import { join } from "node:path"
import { PROTOCOL_VERSION } from "@yukioshi/agents/protocol"
import { ensureAgentsDir, socketPath } from "@yukioshi/agents/socket"
import { watchUsageStream } from "@yukioshi/agents/usage-watch"
import { startFakeBackend, type FakeBackend } from "@yukioshi/agents/testing"
import { createUsageStore, OLDER_BACKEND_HINT, startUsageMonitor } from "../../src/agents/usage-monitor"
import type { AgentNotice } from "../../src/agents/notices"

// Merely opening the window: the usage watch connects passively against the real protocol (the fake backend answers
// the same wire format). It must never start a backend, never ask an older one to finish, and never restart it.

let dataDir: string
let backend: FakeBackend | undefined

beforeEach(async () => {
  dataDir = mkdtempSync(join(socketRoot(), "yuki-usage-passive-"))
  await ensureAgentsDir(dataDir)
})

afterEach(async () => {
  await backend?.close()
  backend = undefined
  rmSync(dataDir, { recursive: true, force: true })
})

/** The watch the window uses: passive, the same stream the monitor gets in the TUI. */
const passiveClient = () => ({
  watchUsage: (request?: { signal?: AbortSignal }) => watchUsageStream({ dataDir, startIfMissing: false }, request),
})

async function until(condition: () => boolean, ms = 3000) {
  const deadline = Date.now() + ms
  while (!condition() && Date.now() < deadline) await Bun.sleep(10)
}

describe("opening the window connects passively", () => {
  test("an older backend with a running job is not asked to finish or restarted; the sidebar says unavailable", async () => {
    backend = await startFakeBackend({
      socket: socketPath(dataDir),
      protocol: PROTOCOL_VERSION - 1,
      handlers: {
        "job.list": () => [{ id: "job-1", agent: "claude", state: "working" }],
        "server.finish": () => {
          throw Object.assign(new Error("a job is running"), { rpcCode: -32010 })
        },
      },
    })
    const store = createUsageStore()
    const toasts: AgentNotice[] = []
    const stop = startUsageMonitor({
      enabled: true,
      backgroundAgents: async () => true,
      client: async () => passiveClient(),
      store,
      notify: (value) => toasts.push(value),
    })
    await until(() => store.unavailable() !== undefined)
    stop()

    expect(store.unavailable()).toBe(OLDER_BACKEND_HINT)
    expect(store.watching()).toBe(false)
    expect(toasts).toEqual([])
    expect(backend.calls.map((call) => call.method)).not.toContain("server.finish")
    expect(backend.calls.map((call) => call.method)).not.toContain("job.list")
    expect(backend.finished).toBe(false)
  })

  test("no backend running: nothing is started, no toast, and the window waits quietly", async () => {
    const store = createUsageStore()
    const toasts: AgentNotice[] = []
    const stop = startUsageMonitor({
      enabled: true,
      backgroundAgents: async () => true,
      client: async () => passiveClient(),
      store,
      notify: (value) => toasts.push(value),
    })
    await Bun.sleep(120)
    stop()

    expect(existsSync(socketPath(dataDir))).toBe(false)
    expect(toasts).toEqual([])
    expect(store.unavailable()).toBeUndefined()
  })
})
