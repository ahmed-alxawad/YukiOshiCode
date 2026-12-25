import { describe, expect, test } from "bun:test"
import { runAgentPrompt, type AgentCommandContext } from "../../src/agents/dispatch"
import type { AgentNotice } from "../../src/agents/notices"
import { fakeClient } from "./fake-client"

const started = { id: "j7", agent: "claude", state: "working" }

function setup(handlers: Record<string, (params: any) => unknown> = {}, readOnly = false) {
  const client = fakeClient(handlers)
  const notices: AgentNotice[] = []
  const shown = { usage: [] as unknown[], plan: [] as unknown[], jobs: [] as boolean[], open: [] as string[] }
  const context: AgentCommandContext = {
    session: { client: async () => client as any, close: async () => {} },
    directory: "/work/project",
    readOnly,
    newId: () => "client-1",
    ui: {
      notify: (notice) => notices.push(notice),
      usage: (reports) => shown.usage.push(reports),
      plan: (plan) => shown.plan.push(plan),
      jobs: () => shown.jobs.push(true),
      open: (target) => shown.open.push(target),
    },
  }
  return { client, notices, shown, context }
}

describe("agent prompt dispatch", () => {
  test("starts a task in the project folder with a client id and no policy", async () => {
    const { client, notices, context } = setup({ "job.start": () => started })
    const used = await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" }, context)
    expect(used).toBe(true)
    expect(client.calls).toEqual([
      {
        method: "job.start",
        params: { client_id: "client-1", agent: "claude", prompt: "fix it", cwd: "/work/project" },
      },
    ])
    expect(notices[0]?.message).toBe("Claude Code job j7 is working. Open %jobs to follow it.")
  })

  test("in plan mode a started task may only read", async () => {
    const { client, context } = setup({ "job.start": () => started }, true)
    await runAgentPrompt({ kind: "task", agent: "auto", task: "look" }, context)
    expect((client.calls[0]!.params as any).policy).toEqual({ access: "read_only", network: false, rules: [] })
  })

  test("a task without words keeps the text and asks for the task", async () => {
    const { client, notices, context } = setup()
    expect(await runAgentPrompt({ kind: "task", agent: "codex", task: "" }, context)).toBe(false)
    expect(client.calls).toEqual([])
    expect(notices[0]?.title).toBe("No task")
  })

  test("a failed start throws, so the caller can keep the text", async () => {
    const { context } = setup({ "job.start": () => Promise.reject(new Error("no program")) })
    await expect(runAgentPrompt({ kind: "task", agent: "claude", task: "x" }, context)).rejects.toThrow("no program")
  })

  test("usage asks for fresh numbers and hands them to the dialog", async () => {
    const reports = [{ agent: "claude", windows: [], fetched: 1, source: "status line", note: null }]
    const { client, shown, context } = setup({ "usage.get": () => reports })
    expect(await runAgentPrompt({ kind: "usage" }, context)).toBe(true)
    expect(client.calls).toEqual([{ method: "usage.get", params: { fresh: true } }])
    expect(shown.usage).toEqual([reports])
  })

  test("plan previews automatic choice, with the task when there is one", async () => {
    const plan = { agent: "codex", model: null, effort: null, reason: "most quota", others: [] }
    const { client, shown, context } = setup({ "plan.preview": () => plan })
    await runAgentPrompt({ kind: "plan", task: "rename a file" }, context)
    await runAgentPrompt({ kind: "plan", task: "" }, context)
    expect(client.calls.map((call) => call.params)).toEqual([
      { agent: "auto", prompt: "rename a file" },
      { agent: "auto", prompt: undefined },
    ])
    expect(shown.plan).toEqual([plan, plan])
  })

  test("jobs and open are handed to the screen", async () => {
    const { shown, context } = setup()
    expect(await runAgentPrompt({ kind: "jobs" }, context)).toBe(true)
    expect(await runAgentPrompt({ kind: "open", target: "j7" }, context)).toBe(true)
    expect(shown.jobs).toEqual([true])
    expect(shown.open).toEqual(["j7"])
  })
})
