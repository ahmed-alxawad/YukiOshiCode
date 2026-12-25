import { describe, expect, test } from "bun:test"
import { runAgentPrompt, type AgentCommandContext, type JobSetup } from "../../src/agents/dispatch"
import type { AgentNotice } from "../../src/agents/notices"
import type { PermissionMode } from "../../src/context/permission"
import { fakeClient } from "./fake-client"

const started = { id: "j7", agent: "claude", state: "working" }

const allowed: JobSetup = {
  enabled: true,
  reservePercent: 10,
  limits: { minutes: 60, turns: 50, costUsd: null },
  policy: { access: "project", network: false, rules: [] },
}

function setup(
  handlers: Record<string, (params: any) => unknown> = {},
  options: { setup?: JobSetup | Error; sessionID?: string; attachments?: boolean; mode?: PermissionMode } = {},
) {
  const client = fakeClient(handlers)
  const notices: AgentNotice[] = []
  const shown = { usage: [] as unknown[], plan: [] as unknown[], jobs: [] as boolean[], open: [] as string[] }
  const clients = { connected: 0 }
  const context: AgentCommandContext = {
    session: {
      client: async () => {
        clients.connected += 1
        return client as any
      },
      watchRunning: async () => {},
      close: async () => {},
    },
    directory: "/work/project",
    sessionID: "sessionID" in options ? options.sessionID : "s1",
    attachments: options.attachments ?? false,
    mode: options.mode ?? "manual",
    setup: async () => {
      if (options.setup instanceof Error) throw options.setup
      return options.setup ?? allowed
    },
    newId: () => "client-1",
    ui: {
      notify: (notice) => notices.push(notice),
      usage: (reports) => shown.usage.push(reports),
      plan: (plan) => shown.plan.push(plan),
      jobs: () => shown.jobs.push(true),
      open: (target) => shown.open.push(target),
    },
  }
  return { client, notices, shown, context, clients }
}

describe("agent prompt dispatch", () => {
  test("starts a task in the project folder with the policy and limits of the session", async () => {
    const { client, notices, context } = setup({ "job.start": () => started })
    const outcome = await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" }, context)
    expect(outcome).toBe("used")
    expect(client.calls).toEqual([
      {
        method: "job.start",
        params: {
          client_id: "client-1",
          agent: "claude",
          prompt: "fix it",
          cwd: "/work/project",
          policy: allowed.policy,
          limits: { minutes: 60, turns: 50, cost_usd: null },
        },
      },
    ])
    expect(notices[0]?.message).toBe("Claude Code job j7 is working. Open %jobs to follow it.")
  })

  test("a deny rule of the user reaches the job", async () => {
    const policy = {
      access: "project" as const,
      network: false,
      rules: [{ action: "command" as const, pattern: "git push", effect: "deny" as const }],
    }
    const { client, context } = setup({ "job.start": () => started }, { setup: { ...allowed, policy } })
    await runAgentPrompt({ kind: "task", agent: "claude", task: "push" }, context)
    expect((client.calls[0]!.params as any).policy).toEqual(policy)
  })

  test("in plan mode the policy of the session is read only", async () => {
    const readOnly = { access: "read_only" as const, network: false, rules: [] }
    const { client, context } = setup({ "job.start": () => started }, { setup: { ...allowed, policy: readOnly } })
    await runAgentPrompt({ kind: "task", agent: "auto", task: "look" }, context)
    expect((client.calls[0]!.params as any).policy).toEqual(readOnly)
  })

  test("with agents switched off a % word is ordinary text and nothing starts", async () => {
    const { client, notices, clients, context } = setup(
      { "job.start": () => started },
      { setup: { ...allowed, enabled: false } },
    )
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)).toBe("ordinary")
    expect(await runAgentPrompt({ kind: "usage" }, context)).toBe("ordinary")
    expect(client.calls).toEqual([])
    expect(clients.connected).toBe(0)
    expect(notices).toEqual([])
  })

  test("when the setup cannot be read the prompt fails and no job starts", async () => {
    const { client, context } = setup(
      { "job.start": () => started },
      { setup: new Error("The agents setting is wrong.") },
    )
    await expect(runAgentPrompt({ kind: "task", agent: "claude", task: "x" }, context)).rejects.toThrow(
      "The agents setting is wrong.",
    )
    expect(client.calls).toEqual([])
  })

  test("a task in a new conversation starts with the rules of the agent and the shown mode", async () => {
    const { client, context } = setup({ "job.start": () => started }, { sessionID: undefined, mode: "auto" })
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "x" }, context)).toBe("used")
    expect(client.calls.map((call) => call.method)).toEqual(["job.start"])
  })

  test("in plan mode a task in a new conversation is kept, never run with looser rules", async () => {
    const { client, notices, context } = setup(
      { "job.start": () => started },
      { sessionID: undefined, mode: "plan" },
    )
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "x" }, context)).toBe("kept")
    expect(client.calls).toEqual([])
    expect(notices[0]?.title).toBe("Plan mode needs a message first")
  })

  test("a task with attachments keeps the text and says so", async () => {
    const { client, notices, context } = setup({ "job.start": () => started }, { attachments: true })
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "x" }, context)).toBe("kept")
    expect(client.calls).toEqual([])
    expect(notices[0]?.title).toBe("Agents take text only")
  })

  test("a task without words keeps the text and asks for the task", async () => {
    const { client, notices, context } = setup()
    expect(await runAgentPrompt({ kind: "task", agent: "codex", task: "" }, context)).toBe("kept")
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
    expect(await runAgentPrompt({ kind: "usage" }, context)).toBe("used")
    expect(client.calls).toEqual([{ method: "usage.get", params: { fresh: true } }])
    expect(shown.usage).toEqual([reports])
  })

  test("plan previews automatic choice with the reserve, and the task when there is one", async () => {
    const plan = { agent: "codex", model: null, effort: null, reason: "most quota", others: [] }
    const { client, shown, context } = setup({ "plan.preview": () => plan })
    await runAgentPrompt({ kind: "plan", task: "rename a file" }, context)
    await runAgentPrompt({ kind: "plan", task: "" }, context)
    const reserve = { claude: 10, codex: 10, antigravity: 10, opencode: 10 }
    expect(client.calls.map((call) => call.params)).toEqual([
      { agent: "auto", prompt: "rename a file", reserve },
      { agent: "auto", prompt: undefined, reserve },
    ])
    expect(shown.plan).toEqual([plan, plan])
  })

  test("jobs and open are handed to the screen", async () => {
    const { shown, context } = setup()
    expect(await runAgentPrompt({ kind: "jobs" }, context)).toBe("used")
    expect(await runAgentPrompt({ kind: "open", target: "j7" }, context)).toBe("used")
    expect(shown.jobs).toEqual([true])
    expect(shown.open).toEqual(["j7"])
  })
})
