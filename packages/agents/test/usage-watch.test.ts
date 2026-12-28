import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import type { AgentsClient } from "../src/api"
import type { ConnectOptions } from "../src/api"
import { socketPath } from "../src/socket"
import { startFakeBackend, type FakeBackend } from "../src/testing"
import type { UsageSnapshot, UsageUpdate } from "../src/types"
import { makeDataDir, removeDataDir } from "./helpers"

let dataDir: string
let backend: FakeBackend | undefined
const clients: AgentsClient[] = []

beforeEach(async () => {
  dataDir = await makeDataDir()
})

afterEach(async () => {
  for (const client of clients.splice(0)) await client.close()
  await backend?.close()
  backend = undefined
  await removeDataDir(dataDir)
})

function serve(options: Omit<Parameters<typeof startFakeBackend>[0], "socket"> = {}) {
  return startFakeBackend({ socket: socketPath(dataDir), ...options }).then((started) => {
    backend = started
    return started
  })
}

async function open(options: Partial<ConnectOptions> = {}): Promise<AgentsClient> {
  const client = await connect({ dataDir, startIfMissing: false, ...options })
  clients.push(client)
  return client
}

const snapshot = (percent: number): UsageSnapshot => ({
  reports: [
    {
      agent: "claude",
      windows: [
        { name: "5 hours", percent_left: percent, resets_at: 2_000_000, minutes: 300, model: null },
        { name: "week", percent_left: 60, resets_at: null, minutes: 10080, model: null },
        { name: "week", percent_left: 40, resets_at: 3_000_000, minutes: 10080, model: "opus" },
      ],
      fetched: 1_000_000,
      source: "the Claude Code limits",
      note: null,
    },
  ],
  costs: [{ agent: "claude", model: "sonnet", jobs: 2, tokens_avg: 1200, percent_avg: 3.5, window: "5 hours" }],
})

/** Takes the next update, failing the test if none comes in time. */
async function next(iterator: AsyncIterator<UsageUpdate>): Promise<UsageUpdate> {
  const result = await iterator.next()
  if (result.done) throw new Error("the watch ended")
  return result.value
}

describe("watch the usage", () => {
  test("yields the snapshot first as changed, then each change and each notice", async () => {
    const started = await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()

    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })
    expect(started.calls.filter((call) => call.method === "usage.watch")).toEqual([
      { method: "usage.watch", params: { on: true } },
    ])

    started.notifyWatchers("usage.changed", snapshot(70))
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(70) })

    started.notifyWatchers("usage.notice", {
      agent: "claude",
      window: "5 hours",
      level: "20",
      percent_left: 19,
      resets_at: 2_000_000,
    })
    expect(await next(iterator)).toEqual({
      type: "notice",
      agent: "claude",
      window: "5 hours",
      level: "20",
      percent_left: 19,
      resets_at: 2_000_000,
    })
    await iterator.return?.()
  })

  test("two watchers each get the snapshot and every notification", async () => {
    const started = await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const first = client.watchUsage()[Symbol.asyncIterator]()
    const second = client.watchUsage()[Symbol.asyncIterator]()
    expect(await next(first)).toEqual({ type: "changed", ...snapshot(80) })
    expect(await next(second)).toEqual({ type: "changed", ...snapshot(80) })

    started.notifyWatchers("usage.changed", snapshot(10))
    expect(await next(first)).toEqual({ type: "changed", ...snapshot(10) })
    expect(await next(second)).toEqual({ type: "changed", ...snapshot(10) })
    await first.return?.()
    await second.return?.()
  })

  test("a lost connection is watched again after a backoff, with a new snapshot first", async () => {
    const started = await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })

    started.dropConnections()
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })
    started.notifyWatchers("usage.changed", snapshot(55))
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(55) })
    await iterator.return?.()
  })

  test("an older backend that does not know usage.watch ends the watch quietly", async () => {
    await serve({ handlers: {} })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()
    expect(await iterator.next()).toEqual({ done: true, value: undefined })
  })

  test("an abort ends the watch and closes its connection", async () => {
    const started = await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const controller = new AbortController()
    const iterator = client.watchUsage({ signal: controller.signal })[Symbol.asyncIterator]()
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })

    controller.abort()
    expect(await iterator.next()).toEqual({ done: true, value: undefined })
    // The backend no longer counts this connection as a watcher.
    await waitUntil(() => started.watching === 0)
    expect(started.watching).toBe(0)
  })

  test("closing the client ends every watch", async () => {
    await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })

    await client.close()
    clients.splice(clients.indexOf(client), 1)
    expect(await iterator.next()).toEqual({ done: true, value: undefined })
  })

  test("unknown and malformed notifications are ignored", async () => {
    const started = await serve({ handlers: { "usage.watch": () => snapshot(80) } })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(80) })

    started.notifyWatchers("usage.unknown", { anything: true })
    started.notifyWatchers("usage.changed", null)
    started.notifyWatchers("usage.changed", { reports: "not a list", costs: [] })
    started.notifyWatchers("usage.notice", { agent: "claude", window: "week", level: "7", percent_left: 3, resets_at: null })
    started.notifyWatchers("usage.notice", { agent: "claude", window: "week", level: "5", percent_left: "3", resets_at: null })
    started.notifyWatchers("usage.notice", "text")
    started.notifyWatchers("usage.changed", snapshot(33))
    // Only the valid change arrives: nothing between the snapshot and it.
    expect(await next(iterator)).toEqual({ type: "changed", ...snapshot(33) })
    await iterator.return?.()
  })

  test("a snapshot without its lists is shown as empty, not guessed", async () => {
    await serve({ handlers: { "usage.watch": () => ({}) } })
    const client = await open()
    const iterator = client.watchUsage()[Symbol.asyncIterator]()
    expect(await next(iterator)).toEqual({ type: "changed", reports: [], costs: [] })
    await iterator.return?.()
  })
})

async function waitUntil(check: () => boolean, ms = 2000): Promise<void> {
  const deadline = Date.now() + ms
  while (!check() && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 20))
}
