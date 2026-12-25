import { describe, expect, test } from "bun:test"
import type { AgentNotice } from "../../src/agents/notices"
import { AgentsError } from "@yukioshi/agents"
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
    expect(await session.client()).toBe(client as any)
    expect(await session.client()).toBe(client as any)
    expect(seen).toEqual([{ dataDir: "/data", startIfMissing: true }])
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
    expect(client.calls.find((call) => call.method === "job.list")?.params).toEqual({ all: true })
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
    expect(seen).toEqual([{ dataDir: "/data", startIfMissing: false }])
    await session.client()
    expect(seen).toEqual([
      { dataDir: "/data", startIfMissing: false },
      { dataDir: "/data", startIfMissing: true },
    ])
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
})
