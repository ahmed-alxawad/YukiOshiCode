import { describe, expect, test } from "bun:test"
import { noAgentHost, noticeOfEvent } from "../../src/agents/host"
import { runAgentPrompt, type AgentCommandContext, type AgentCommandUi } from "../../src/agents/dispatch"
import { parseAgentPrompt } from "../../src/agents/prefix"
import { fakeHost, fakeJob } from "./fake-host"
import type { AgentNotice } from "../../src/agents/notices"
import type { JobResult } from "@yukioshi/agents/types"

const result = (job: ReturnType<typeof fakeJob>): JobResult => ({
  job: job.id,
  state: job.state,
  text: "fake answer",
  structured: null,
  files: [],
  tokens: job.tokens,
  error: null,
})

describe("notices of job events", () => {
  test("a job that waits for an answer says so", () => {
    expect(noticeOfEvent({ type: "job.state", job: fakeJob("waiting") })).toEqual({
      variant: "warning",
      title: "Agent needs an answer",
      message: "Claude Code job j1 is waiting. Open %jobs to answer.",
    })
  })

  test("a failed job names the reason once, for the notice and the state alike", () => {
    const job = { ...fakeJob("failed"), error: "claude is not installed" }
    const told = {
      variant: "error" as const,
      title: "Claude Code job failed",
      message: "claude is not installed. Open %jobs for the details.",
    }
    expect(noticeOfEvent({ type: "job.state", job })).toEqual(told)
    expect(noticeOfEvent({ type: "job.notice", job, level: "error", text: "job j1 has failed" })).toEqual(told)
  })

  test("a finished job is announced with its final state", () => {
    const job = fakeJob("done")
    expect(noticeOfEvent({ type: "job.finished", job, result: result(job) })?.variant).toBe("success")
    // A warning of the backend (a refused host) is shown on its job; its control characters are shown as \\xNN text.
    const notice = noticeOfEvent({ type: "job.notice", job, level: "warning", text: "host \u001b]52;c;x\u0007example.com refused" })
    expect(notice).toEqual({ variant: "warning", title: "Agent job notice", message: `Job ${job.id}: host \\x1b]52;c;x\\x07example.com refused` })
    expect(notice?.message).not.toContain("\u001b")
  })

  test("a job that is still working makes no notice", () => {
    expect(noticeOfEvent({ type: "job.state", job: fakeJob("working") })).toBeUndefined()
  })
})

describe("the backend off or missing", () => {
  const context = (setup: AgentCommandContext["setup"]) => {
    const notices: AgentNotice[] = []
    const ui: AgentCommandUi = {
      notify: (notice) => notices.push(notice),
      usage: () => {},
      plan: () => {},
      jobs: () => {},
      open: () => {},
    }
    const ctx: AgentCommandContext = {
      session: { client: async () => { throw new Error("no backend") }, watchRunning: async () => {}, pause: async () => ({ paused: false }), close: async () => {} },
      ui,
      directory: "/fake/project",
      sessionID: undefined,
      mode: "manual",
      attachments: false,
      setup,
      trust: async () => "refused",
      newId: () => "fake-id",
    }
    return { ctx, notices }
  }

  test("the default host gives the setup as disabled, so a % prompt is kept with the reason and never goes to the model", async () => {
    const { ctx, notices } = context(() => noAgentHost.setup("claude", undefined))
    const prompt = parseAgentPrompt("%claude fix the test")
    expect(prompt).toBeDefined()
    expect(await runAgentPrompt(prompt!, ctx)).toBe("kept")
    expect(notices.length).toBe(1)
  })

  test("a host whose setup cannot be read fails the prompt, so no job starts blind", async () => {
    const host = fakeHost({ setup: new Error("server is down") })
    const { ctx, notices } = context(() => host.setup("claude", undefined))
    // The prompt hook in context.tsx turns this rejection into a toast and keeps the text.
    await expect(runAgentPrompt(parseAgentPrompt("%claude fix the test")!, ctx)).rejects.toThrow("server is down")
    expect(notices).toEqual([])
  })

  test("a disabled host lets the event stream start and stop without a backend", () => {
    const host = fakeHost({ setup: { enabled: false, reservePercent: 0, limits: { minutes: 0, turns: 0, costUsd: null }, policy: {} } })
    const seen: string[] = []
    const off = host.events((event) => seen.push(event.type))
    host.emit({ type: "job.state", job: fakeJob("waiting") })
    off()
    host.emit({ type: "job.state", job: fakeJob("done") })
    expect(seen).toEqual(["job.state"])
    expect(host.subscribers()).toBe(0)
  })
})
