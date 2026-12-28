import { describe, expect, test } from "bun:test"
import { AgentsError, type AgentsClient, type JobCost, type UsageReport } from "@yukioshi/agents"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { runJobs, type JobsDeps } from "../../src/agents/jobs"
import { formatAge, formatReset, readUsage, renderUsage } from "../../src/agents/usage"

const NOW = Date.UTC(2026, 11, 27, 12, 0)
const MINUTE = 60_000

const settings = {
  enabled: true, reservePercent: 10, keepRunning: false, requireAgentSandbox: false, sandbox: true, vm: { engine: "off" }, envKeep: {}, maxRunning: 8,
  limits: { minutes: 30, turns: 50, costUsd: null }, programs: {}, network: "service", allowHosts: [],
} as Settings

const claude: UsageReport = {
  agent: "claude",
  windows: [
    { name: "5 hours", percent_left: 72.4, resets_at: NOW + 130 * MINUTE, minutes: 300, model: null },
    { name: "week", percent_left: 40, resets_at: null, minutes: 10080, model: null },
    { name: "week", percent_left: 15, resets_at: NOW + 4 * 24 * 60 * MINUTE, minutes: 10080, model: "opus" },
  ],
  fetched: NOW - 5 * MINUTE,
  source: "the Claude Code limits",
  note: null,
}

const cost: JobCost = { agent: "claude", model: "sonnet", jobs: 2, tokens_avg: 1200, percent_avg: 3.5, window: "5 hours" }

/** A client that answers each method from a table and records the calls. A missing answer is an older backend. */
function client(answers: Record<string, unknown>, calls: Array<[string, unknown]> = []): AgentsClient {
  return {
    call: async (method: string, params: unknown) => {
      calls.push([method, params])
      if (!(method in answers)) throw new AgentsError("rpc", `method not found: ${method}`, { rpcCode: -32601 })
      const answer = answers[method]
      if (answer instanceof Error) throw answer
      return answer
    },
    events: () => (async function* () {})(),
    close: async () => {},
  } as unknown as AgentsClient
}

function deps(value: AgentsClient) {
  const out: string[] = []
  const err: string[] = []
  const jobs: JobsDeps = { client: value, settings, directory: "/project", isTerminal: false, out: (t) => out.push(t), err: (t) => err.push(t) }
  return { jobs, out, err }
}

describe("age and reset words", () => {
  test("an old value shows its age; a read time after now is not guessed at", () => {
    expect(formatAge(NOW - 10_000, NOW)).toBe("just now")
    expect(formatAge(NOW - 5 * MINUTE, NOW)).toBe("5 min ago")
    expect(formatAge(NOW - 3 * 60 * MINUTE, NOW)).toBe("3 h ago")
    expect(formatAge(NOW - 50 * 60 * MINUTE, NOW)).toBe("2 d ago")
    expect(formatAge(NOW + MINUTE, NOW)).toBe("at an unknown time")
  })

  test("an unknown reset time is said so, and a passed one resets now", () => {
    expect(formatReset(null, NOW)).toBe("reset time unknown")
    expect(formatReset(NOW + 130 * MINUTE, NOW)).toBe("resets in 2h 10m")
    expect(formatReset(NOW - MINUTE, NOW)).toBe("resets now")
  })
})

describe("the usage text", () => {
  test("shows the 5 hour, the week and the per-model windows with percent left, reset and age", () => {
    const text = renderUsage({ reports: [claude], costs: [cost] }, NOW)
    expect(text).toContain("Claude Code: from the Claude Code limits, read 5 min ago")
    expect(text).toContain("  5 hours: 72% left, resets in 2h 10m")
    expect(text).toContain("  week: 40% left, reset time unknown")
    expect(text).toContain("  week (opus): 15% left, resets in 4d 0h")
    expect(text).toContain("Job costs (measured jobs):")
    expect(text).toContain("Claude Code, sonnet: 2 measured jobs, about 1200 tokens and 3.5% of 5 hours each")
  })

  test("an unknown value is unknown, never 0% and never a guess; a failed read says so", () => {
    const failed: UsageReport = { ...claude, windows: [], error: "the limits page did not answer" }
    const text = renderUsage({ reports: [failed], costs: [] }, NOW)
    expect(text).toContain("Last read failed: the limits page did not answer. The values below are the older ones.")
    expect(text).toContain("unknown: no window was read")
    expect(text).not.toContain("0%")
    expect(text).toContain("Job costs: no measured jobs yet.")
  })

  test("an older backend reports the job costs as not reported, not as none", () => {
    expect(renderUsage({ reports: [claude], costs: null }, NOW)).toContain("Job costs: not reported by this agent backend")
  })

  test("a cost whose share could not be measured says so", () => {
    const text = renderUsage({ reports: [], costs: [{ ...cost, model: null, percent_avg: null, window: null }] }, NOW)
    expect(text).toContain("No usage reading.")
    expect(text).toContain("Claude Code, any model: 2 measured jobs, about 1200 tokens and share of the limit not measured")
  })
})

describe("reading usage", () => {
  test("reads the windows fresh when asked, and the costs of the watch snapshot for that agent only", async () => {
    const calls: Array<[string, unknown]> = []
    const other: JobCost = { ...cost, agent: "codex", model: null }
    const value = client({ "usage.get": [claude], "usage.watch": { reports: [], costs: [cost, other] } }, calls)
    const view = await readUsage(value, "claude", true)
    expect(calls).toEqual([
      ["usage.get", { agent: "claude", fresh: true }],
      ["usage.watch", { on: false }],
    ])
    expect(view).toEqual({ reports: [claude], costs: [cost] })
  })

  test("an older backend without the watch gives no costs, and the windows still show", async () => {
    const view = await readUsage(client({ "usage.get": [claude] }), undefined, false)
    expect(view).toEqual({ reports: [claude], costs: null })
  })

  test("a failure that is not an older backend is shown as the error", async () => {
    await expect(readUsage(client({ "usage.get": new Error("backend stopped") }), undefined, false)).rejects.toThrow("backend stopped")
  })
})

describe("jobs usage command", () => {
  test("prints the text, or the windows and costs with --json", async () => {
    const value = client({ "usage.get": [claude], "usage.watch": { reports: [], costs: [cost] } })
    const text = deps(value)
    expect(await runJobs(["usage"], text.jobs)).toBe(0)
    expect(text.out.join("\n")).toContain("  week (opus): 15% left")

    const json = deps(value)
    expect(await runJobs(["usage", "--json"], json.jobs)).toBe(0)
    expect(JSON.parse(json.out[0]!)).toEqual({ reports: [claude], costs: [cost] })
  })

  test("--fresh asks the backend for a fresh reading", async () => {
    const calls: Array<[string, unknown]> = []
    const run = deps(client({ "usage.get": [], "usage.watch": { reports: [], costs: [] } }, calls))
    expect(await runJobs(["usage", "--fresh"], run.jobs)).toBe(0)
    expect(calls[0]).toEqual(["usage.get", { agent: undefined, fresh: true }])
  })

  test("an unknown agent is a usage error", async () => {
    const run = deps(client({}))
    expect(await runJobs(["usage", "bogus"], run.jobs)).toBe(2)
    expect(run.err.join("\n")).toContain('Unknown agent "bogus"')
  })
})
