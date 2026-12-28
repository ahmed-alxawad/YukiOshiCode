import { describe, expect, test } from "bun:test"
import type { AgentNotice } from "../../src/agents/notices"
import { AgentsError } from "@yukioshi/agents"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { PausedError, writePause } from "@yukioshi/core/background-agents/pause"
import { createAgentSession } from "../../src/agents/session"
import { fakeClient } from "./fake-client"

const job = (id: string, state: string, last_seq = 0) => ({ id, agent: "claude", state, last_seq })

describe("agent session", () => {
  test("connects once, on first use, and starts the backend only then", async () => {
    const seen: unknown[] = []
    const client = fakeClient({ "job.list": () => [] })
    const session = createAgentSession({
      dataDir: "/data",
      notify() {},
      connect: async (options) => {
        seen.push(options)
        return client as any
      },
    })
    expect(seen).toEqual([])
    // The client is wrapped once (see pausedClient), so every call gets the same wrapper.
    const first = await session.client()
    expect(await session.client()).toBe(first)
    expect(seen).toEqual([{ dataDir: "/data", startIfMissing: true, onSettings: expect.any(Function) }])
    await session.close()
  })

  test("an older backend with running jobs is restarted only on the user's yes", async () => {
    for (const yes of [false, true]) {
      const asked: string[] = []
      const restarts: unknown[] = []
      const session = createAgentSession({
        dataDir: "/data",
        notify() {},
        confirmRestart: async (message) => (asked.push(message), yes),
        connect: async (options) => {
          restarts.push(options.restartOlder)
          if (!options.restartOlder) throw new AgentsError("older_busy", "1 running job")
          return fakeClient({ "job.list": () => [] }) as any
        },
      })
      const result = await session.client().then(
        () => "connected",
        (error: AgentsError) => error.code,
      )
      expect(asked).toEqual(["1 running job"])
      expect(result).toBe(yes ? "connected" : "older_busy")
      expect(restarts).toEqual(yes ? [undefined, true] : [undefined])
      await session.close()
    }
  })

  test("a backend that is started gets the settings of the configuration", async () => {
    const seen: unknown[] = []
    const session = createAgentSession({
      dataDir: "/data",
      notify() {},
      backend: async () => ({ keepRunning: true, maxRunning: 4 }),
      connect: async (options) => {
        seen.push(options)
        return fakeClient() as any
      },
    })
    await session.client()
    expect(seen).toEqual([
      {
        dataDir: "/data",
        startIfMissing: true,
        keepRunning: true,
        maxRunning: 4,
        onSettings: expect.any(Function),
        currentSettings: expect.any(Function),
      },
    ])
    await session.close()
  })


  test("a failed connection is reported and the next use tries again", async () => {
    let attempts = 0
    const session = createAgentSession({
      dataDir: "/data",
      notify() {},
      connect: async () => {
        attempts += 1
        if (attempts === 1) throw new Error("backend did not start")
        return fakeClient() as any
      },
    })
    await expect(session.client()).rejects.toThrow("backend did not start")
    await expect(session.client()).resolves.toBeDefined()
    expect(attempts).toBe(2)
    await session.close()
  })

  test("reports jobs that need the user, and skips events already on record", async () => {
    const notices: AgentNotice[] = []
    const client = fakeClient(
      {
        "job.list": () => [job("j1", "working", 7)],
        "job.get": (params: { job: string }) => job(params.job, "waiting"),
      },
      [
        { seq: 5, job: "j0", time: 0, type: "state", state: "done" },
        { seq: 8, job: "j1", time: 0, type: "text", delta: "hi" },
        { seq: 9, job: "j1", time: 0, type: "state", state: "waiting" },
      ],
    )
    const session = createAgentSession({
      dataDir: "/data",
      notify: (notice) => notices.push(notice),
      connect: async () => client as any,
    })
    await session.client()
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(client.calls.find((call) => call.method === "job.list")?.params).toEqual({ all: true, limit: 100 })
    expect(notices).toEqual([
      {
        variant: "warning",
        title: "Agent needs an answer",
        message: "Claude Code job j1 is waiting. Open %jobs to answer.",
      },
    ])
    await session.close()
  })

  test("watching a running backend never starts one", async () => {
    const seen: unknown[] = []
    const session = createAgentSession({
      dataDir: "/data",
      notify() {},
      connect: async (options) => {
        seen.push(options)
        if (!options.startIfMissing)
          throw new AgentsError("not_running", "No agent backend answers at /data/agents.sock.")
        return fakeClient({ "job.list": () => [] }) as any
      },
    })
    await session.watchRunning()
    expect(seen).toEqual([{ dataDir: "/data", startIfMissing: false, onSettings: expect.any(Function) }])
    await session.client()
    expect(seen).toEqual([
      { dataDir: "/data", startIfMissing: false, onSettings: expect.any(Function) },
      { dataDir: "/data", startIfMissing: true, onSettings: expect.any(Function) },
    ])
    await session.close()
  })

  test("a change of the backend settings is shown as a toast: a warning when it closes things, else info", async () => {
    const notices: AgentNotice[] = []
    const session = createAgentSession({
      connect: async (options) => {
        options.onSettings?.([{ kind: "stricter", terminals: true }, { kind: "next_session" }])
        return fakeClient({ "job.list": () => [] }) as any
      },
      dataDir: "/data",
      notify: (notice) => notices.push(notice),
    })
    await session.client()
    expect(notices.map((notice) => notice.variant)).toEqual(["warning", "info"])
    expect(notices[0]?.message).toContain("close this terminal to use the new settings")
    await session.close()
  })

  test("watching a running backend reports its jobs before any % use", async () => {
    const notices: AgentNotice[] = []
    const client = fakeClient(
      {
        "job.list": () => [job("j1", "working", 0)],
        "job.get": (params: { job: string }) => job(params.job, "waiting"),
      },
      [{ seq: 3, job: "j1", time: 0, type: "state", state: "waiting" }],
    )
    const session = createAgentSession({
      dataDir: "/data",
      notify: (notice) => notices.push(notice),
      connect: async () => client as any,
    })
    await session.watchRunning()
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(notices.map((notice) => notice.title)).toEqual(["Agent needs an answer"])
    await session.close()
    expect(client.closed).toBe(true)
  })

  test("close stops the event stream and closes the client", async () => {
    const client = fakeClient({ "job.list": () => [] })
    const session = createAgentSession({ dataDir: "/data", notify() {}, connect: async () => client as any })
    await session.client()
    await new Promise((resolve) => setTimeout(resolve, 10))
    await session.close()
    expect(client.eventsEnded).toBe(true)
    expect(client.closed).toBe(true)
  })

  test("close before any use does nothing", async () => {
    let connected = false
    const session = createAgentSession({
      dataDir: "/data",
      notify() {},
      connect: async () => {
        connected = true
        return fakeClient() as any
      },
    })
    await session.close()
    expect(connected).toBe(false)
  })

  test("while paused, the session refuses job.start and job.send, and the pause is read at each call", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "yuki-session-pause-"))
    try {
      const client = fakeClient({
        "job.list": () => [],
        "job.start": () => job("job-1", "running"),
        "job.send": () => job("job-1", "running"),
        "job.stop": () => job("job-1", "stopped"),
      })
      const session = createAgentSession({ dataDir, notify() {}, connect: async () => client as any })
      const connected = await session.client()
      await writePause(dataDir, true, new Date("2026-12-27T01:00:00.000Z"))
      expect(await session.pause()).toEqual({ paused: true, since: "2026-12-27T01:00:00.000Z" })
      await expect(connected.call("job.start", {} as any)).rejects.toBeInstanceOf(PausedError)
      await expect(connected.call("job.send", { job: "job-1", text: "more", policy: {} } as any)).rejects.toThrow("paused")
      await connected.call("job.stop", { job: "job-1" })
      expect(client.calls.map((call) => call.method)).not.toContain("job.start")
      expect(client.calls.map((call) => call.method)).not.toContain("job.send")
      await writePause(dataDir, false)
      await connected.call("job.start", {} as any)
      expect(client.calls.map((call) => call.method)).toContain("job.start")
      await session.close()
    } finally {
      rmSync(dataDir, { recursive: true, force: true })
    }
  })
})

describe("agent session usage watch", () => {
  test("the usage watch reaches the backend client through the wrapper, and a pause does not stop it", async () => {
    const watched: unknown[] = []
    const client = {
      ...fakeClient({ "job.list": () => [] }),
      async *watchUsage(options?: { signal?: AbortSignal }) {
        watched.push(options?.signal)
        yield { type: "changed" as const, reports: [], costs: [] }
      },
    }
    const session = createAgentSession({ dataDir: "/data", notify() {}, connect: async () => client as any })
    const wrapped = await session.client()
    const signal = new AbortController().signal
    const updates = []
    for await (const update of wrapped.watchUsage({ signal })) updates.push(update)
    expect(updates).toEqual([{ type: "changed", reports: [], costs: [] }])
    expect(watched).toEqual([signal])
    await session.close()
  })
})

