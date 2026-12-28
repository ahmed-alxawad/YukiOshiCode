import { describe, expect, test } from "bun:test"
import { backendModeOf, runAgentPrompt, type AgentCommandContext, type JobSetup, type TrustAnswer } from "../../src/agents/dispatch"
import type { AgentNotice } from "../../src/agents/notices"
import type { SessionPermissionMode } from "../../src/context/session-permission-mode"

type PermissionMode = Exclude<SessionPermissionMode, "review">
import { fakeClient } from "./fake-client"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { writePause } from "@yukioshi/core/background-agents/pause"
import { createAgentSession } from "../../src/agents/session"

const started = { id: "j7", agent: "claude", state: "working" }

const allowed: JobSetup = {
  enabled: true,
  reservePercent: 10,
  limits: { minutes: 60, turns: 50, costUsd: null },
  policy: { access: "project", network: "off", rules: [] },
}

function setup(
  handlers: Record<string, (params: any) => unknown> = {},
  options: { setup?: JobSetup | Error; sessionID?: string; attachments?: boolean; mode?: PermissionMode; trust?: TrustAnswer } = {},
) {
  const client = fakeClient(handlers)
  const notices: AgentNotice[] = []
  const shown = { usage: [] as unknown[], plan: [] as unknown[], jobs: [] as boolean[], open: [] as string[] }
  const clients = { connected: 0 }
  const asked = { trust: 0 }
  const context: AgentCommandContext = {
    session: {
      client: async () => {
        clients.connected += 1
        return client as any
      },
      watchRunning: async () => {},
      pause: async () => ({ paused: false }),
      close: async () => {},
    },
    directory: "/work/project",
    sessionID: "sessionID" in options ? options.sessionID : "s1",
    attachments: options.attachments ?? false,
    mode: options.mode ?? "manual",
    // A yes counts from the next time the setup is read, as in the server.
    trust: async () => {
      asked.trust += 1
      return options.trust ?? "refused"
    },
    setup: async () => {
      if (options.setup instanceof Error) throw options.setup
      if (asked.trust > 0 && options.trust === "trusted") return allowed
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
  return { client, notices, shown, context, clients, asked }
}

describe("an agent close to its limit", () => {
  const report = (percent: number) => [
    { agent: "claude", windows: [{ name: "week", percent_left: percent, resets_at: null, minutes: null, model: null }], fetched: 0, source: "fake", note: null },
  ]
  const run = async (percent: number) => {
    const { client, notices, context } = setup({ "job.start": () => started })
    context.watchedUsage = () => report(percent) as any
    await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" } as any, context)
    return { client, warnings: notices.filter((notice) => notice.title.includes("close to its limit")) }
  }

  test("is warned about, and the job still starts with the chosen agent", async () => {
    const { client, warnings } = await run(12)
    expect(client.calls.find((call) => call.method === "job.start")?.params).toMatchObject({ agent: "claude" })
    expect(warnings[0]?.message).toContain("week: 12% left")
  })

  test("is not warned about with room left", async () => {
    expect((await run(60)).warnings).toEqual([])
  })
})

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
          session: "continue",
        },
      },
    ])
    expect(notices[0]?.message).toBe("Claude Code job j7 is working. Open %jobs to follow it.")
  })

  test("--new asks for a fresh session and --session names the one to continue", async () => {
    const { client, context } = setup({ "job.start": () => started })
    await runAgentPrompt({ kind: "task", agent: "codex", task: "a", session: "fresh" }, context)
    await runAgentPrompt({ kind: "task", agent: "codex", task: "b", session: { pick: "t-1" } }, context)
    expect(client.calls.map((call) => (call.params as any).session)).toEqual(["fresh", { pick: "t-1" }])
  })

  test("--pick lists the folder's sessions and starts no job", async () => {
    const listing = { agent_lists: false, sessions: [{ id: "t-1", title: "first", updated: null }] }
    const { client, notices, context } = setup({ "session.list": () => listing })
    expect(await runAgentPrompt({ kind: "pick", agent: "claude" }, context)).toBe("used")
    expect(client.calls).toEqual([{ method: "session.list", params: { agent: "claude", folder: "/work/project" } }])
    expect(notices[0]?.message).toContain("t-1  first")
    expect(notices[0]?.message).toContain("YukiOshi ran in this folder")
  })

  test("a deny rule of the user reaches the job", async () => {
    const policy = {
      access: "project" as const,
      network: "off" as const,
      rules: [{ action: "command" as const, pattern: "git push", effect: "deny" as const }],
    }
    const { client, context } = setup({ "job.start": () => started }, { setup: { ...allowed, policy } })
    await runAgentPrompt({ kind: "task", agent: "claude", task: "push" }, context)
    expect((client.calls[0]!.params as any).policy).toEqual(policy)
  })

  test("in plan mode the policy of the session is read only", async () => {
    const readOnly = { access: "read_only" as const, network: "off" as const, rules: [] }
    const { client, context } = setup({ "job.start": () => started }, { setup: { ...allowed, policy: readOnly } })
    await runAgentPrompt({ kind: "task", agent: "auto", task: "look" }, context)
    expect((client.calls[0]!.params as any).policy).toEqual(readOnly)
  })

  test("with agents switched off a % prompt does not go to the model: it stays with the reason", async () => {
    const { client, notices, clients, context } = setup(
      { "job.start": () => started },
      { setup: { ...allowed, enabled: false, blocked: "off" } },
    )
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)).toBe("kept")
    expect(await runAgentPrompt({ kind: "usage" }, context)).toBe("kept")
    expect(client.calls).toEqual([])
    expect(clients.connected).toBe(0)
    expect(notices.map((notice) => notice.title)).toEqual(["Background agents are off", "Background agents are off"])
  })

  test("while the user paused the agents, a task, a message and a resume keep the text and say why, and start nothing", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "yuki-dispatch-pause-"))
    try {
      const { client, notices, context } = setup({ "job.list": () => [], "job.start": () => started, "job.send": () => started })
      // The real session, so the pause is the one the TUI's client path checks (see pausedClient).
      context.session = createAgentSession({ dataDir, notify() {}, connect: async () => client as any })
      await writePause(dataDir, true, new Date("2026-12-27T01:00:00.000Z"))
      expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)).toBe("kept")
      expect(notices.at(-1)?.title).toBe("Background agents are paused")
      expect(notices.at(-1)?.message).toContain("paused since 2026-12-27T01:00:00.000Z")
      expect(client.calls.map((call) => call.method)).not.toContain("job.start")
      await writePause(dataDir, false)
      expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)).toBe("used")
      expect(client.calls.map((call) => call.method)).toContain("job.start")
    } finally {
      rmSync(dataDir, { recursive: true, force: true })
    }
  })

  const untrustedSetup: JobSetup = { ...allowed, enabled: false, blocked: "untrusted" }

  test("usage, jobs and plan start nothing, so an untrusted folder shows them without a question", async () => {
    const run = setup({ "usage.get": () => [], "plan.preview": () => ({}) }, { setup: untrustedSetup })
    expect(await runAgentPrompt({ kind: "usage" }, run.context)).toBe("used")
    expect(await runAgentPrompt({ kind: "jobs" }, run.context)).toBe("used")
    expect(await runAgentPrompt({ kind: "plan", task: "add a page" }, run.context)).toBe("used")
    expect([run.shown.usage.length, run.shown.jobs.length, run.shown.plan.length]).toEqual([1, 1, 1])
    expect(run.asked.trust).toBe(0)
    expect(run.notices).toEqual([])
  })

  test("a task in an untrusted folder asks once and starts after a yes", async () => {
    const run = setup({ "job.start": () => started }, { setup: untrustedSetup, trust: "trusted" })
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" }, run.context)).toBe("used")
    expect(run.asked.trust).toBe(1)
  })

  test("no agent starts in the home folder, and the message says what to do", async () => {
    const run = setup({ "job.start": () => started }, { setup: untrustedSetup, trust: "home" })
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" }, run.context)).toBe("kept")
    expect(run.notices[0]!.title).toBe("Open a project first")
  })

  test("an untrusted project and a missing backend each say why and what to do, and keep the text", async () => {
    const untrusted = setup({ "job.start": () => started }, { setup: { ...allowed, enabled: false, blocked: "untrusted" } })
    expect(await runAgentPrompt({ kind: "task", agent: "claude", task: "fix it" }, untrusted.context)).toBe("kept")
    expect(untrusted.client.calls ?? []).toEqual([])
    expect(untrusted.notices[0]!.title).toBe("Project not trusted")
    expect(untrusted.notices[0]!.message).toContain("yukioshi trust")
    expect(untrusted.notices[0]!.message).not.toContain("restart it")
    const backend = setup({ "job.start": () => started }, { setup: { ...allowed, enabled: false, blocked: "no-backend" } })
    expect(await runAgentPrompt({ kind: "task", agent: "codex", task: "fix" }, backend.context)).toBe("kept")
    expect(backend.notices[0]!.message).toContain("YUKIOSHI_AGENTD")
    expect(backend.client.calls).toEqual([])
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

  test("--docker sends the container choice; a prompt without it sends none", async () => {
    const { client, context } = setup({ "job.start": () => started })
    await runAgentPrompt({ kind: "task", agent: "claude", task: "fix", isolation: "docker" }, context)
    await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)
    expect((client.calls[0]!.params as any).isolation).toBe("docker")
    expect(Object.keys(client.calls[1]!.params as object)).not.toContain("isolation")
  })

  test("a project setup never turns a job into a container", async () => {
    const { client, context } = setup({ "job.start": () => started }, { setup: { ...allowed, isolation: "docker" } as JobSetup })
    await runAgentPrompt({ kind: "task", agent: "claude", task: "fix" }, context)
    expect(Object.keys(client.calls[0]!.params as object)).not.toContain("isolation")
  })

  test("a refused container start is thrown as the backend says and is not retried without it", async () => {
    const refusal = new Error("container protection is off: start the backend with --agent-vm")
    const { client, context } = setup({ "job.start": () => Promise.reject(refusal) })
    await expect(runAgentPrompt({ kind: "task", agent: "claude", task: "x", isolation: "docker" }, context)).rejects.toBe(refusal)
    expect(client.calls).toHaveLength(1)
    expect((client.calls[0]!.params as any).isolation).toBe("docker")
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

describe("backendModeOf", () => {
  test("the four modes the backend knows pass unchanged", () => {
    for (const mode of ["manual", "auto", "auto-all", "plan"] as const) expect(backendModeOf(mode)).toBe(mode)
  })

  test("review asks as manual does, since the backend has no review mode", () => {
    expect(backendModeOf("review")).toBe("manual")
  })
})
