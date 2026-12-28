import { describe, expect, test } from "bun:test"
import type { AgentsClient } from "@yukioshi/agents"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { parseJobsArgs, refusalOf, runJobs, runPauseAction, show, type JobsDeps } from "../../src/agents/jobs"

const settings = {
  enabled: true, reservePercent: 10, keepRunning: false, requireAgentSandbox: false, sandbox: true, vm: { engine: "off" }, envKeep: {}, maxRunning: 8,
  limits: { minutes: 30, turns: 50, costUsd: null }, programs: {}, network: "service", allowHosts: [],
} as Settings

function fakeClient(calls: Array<[string, unknown]>, answer: unknown = { id: "job-1", agent: "claude", state: "running", requests: [], title: null, error: null }): AgentsClient {
  return {
    call: async (method: string, params: unknown) => {
      calls.push([method, params])
      return answer
    },
    events: () => (async function* () {})(),
    close: async () => {},
  } as unknown as AgentsClient
}

function deps(client: AgentsClient, isTerminal = false) {
  const out: string[] = []
  const err: string[] = []
  const value: JobsDeps = {
    client, settings, directory: "/project", isTerminal,
    out: (text) => out.push(text), err: (text) => err.push(text),
  }
  return { value, out, err }
}

describe("jobs words", () => {
  test("run takes the agent name and the text; agy means the antigravity agent", () => {
    expect(parseJobsArgs(["run", "claude", "fix", "it"])).toMatchObject({ action: "start", args: ["fix", "it"], flags: { agent: "claude" } })
    expect(parseJobsArgs(["run", "agy", "x"]).flags.agent).toBe("antigravity")
  })

  test("unknown words are a usage error", () => {
    expect(() => parseJobsArgs(["run", "gpt"])).toThrow("Unknown agent")
    expect(() => parseJobsArgs(["bogus"])).toThrow("usage:")
  })
})

describe("jobs run", () => {
  test("a start sends one job.start and prints the job, exit 0", async () => {
    const calls: Array<[string, unknown]> = []
    const { value, out } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "fix", "it"], value)).toBe(0)
    expect(calls.map(([method]) => method)).toContain("job.start")
    expect(out.join("\n")).toContain("job-1")
  })

  test("--json prints the answer as JSON", async () => {
    const { value, out, err } = deps(fakeClient([], []))
    expect(await runJobs(["list", "--json"], value), err.join()).toBe(0)
    expect(out[0]?.startsWith("[") || out[0]?.startsWith("{")).toBe(true)
  })

  test("a session id goes into the spec as a pick", async () => {
    const calls: Array<[string, unknown]> = []
    const { value } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "x", "--session", "s1"], value)).toBe(0)
    const start = calls.find(([method]) => method === "job.start")?.[1] as { session: unknown }
    expect(start.session).toEqual({ pick: "s1" })
  })

  test("--docker asks for the container, and only the user's own flag does", async () => {
    const calls: Array<[string, unknown]> = []
    const { value } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "x", "--docker"], value)).toBe(0)
    expect((calls.find(([method]) => method === "job.start")?.[1] as { isolation?: string }).isolation).toBe("docker")
    const plain: Array<[string, unknown]> = []
    expect(await runJobs(["run", "claude", "x"], deps(fakeClient(plain)).value)).toBe(0)
    expect("isolation" in (plain.find(([method]) => method === "job.start")?.[1] as object)).toBe(false)
  })

  test("--new starts a fresh session", async () => {
    const calls: Array<[string, unknown]> = []
    const { value } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "x", "--new"], value)).toBe(0)
    expect((calls.find(([method]) => method === "job.start")?.[1] as { session: unknown }).session).toBe("fresh")
  })

  test("a bad --mode is a usage error", async () => {
    const { value, err } = deps(fakeClient([]))
    expect(await runJobs(["list", "--mode", "loud"], value)).toBe(2)
    expect(err[0]).toContain("--mode takes one of")
  })

  test("a backend failure is exit 1 with its message", async () => {
    const client = { call: async () => { throw new Error("no backend") }, events: () => (async function* () {})(), close: async () => {} } as unknown as AgentsClient
    const { value, err } = deps(client)
    expect(await runJobs(["stop", "job-1"], value)).toBe(1)
    expect(err[0]).toContain("no backend")
  })
})

describe("the options of the 1.19.6 agents command", () => {
  test("wait takes --seconds, a whole number up to 600", () => {
    expect(parseJobsArgs(["wait", "job-1", "job-2", "--seconds", "120"])).toMatchObject({
      action: "wait",
      args: ["job-1", "job-2"],
      flags: { seconds: 120 },
    })
    expect(() => parseJobsArgs(["wait", "job-1", "--seconds", "soon"])).toThrow("--seconds takes a whole number")
    expect(() => parseJobsArgs(["wait", "job-1", "--seconds", "601"])).toThrow("--seconds takes a whole number")
  })

  test("answer takes --scope, --option and --text", () => {
    expect(parseJobsArgs(["answer", "job-1", "r1", "deny", "--scope", "session", "--option", "o2", "--text", "no, not that"])).toMatchObject({
      action: "answer",
      args: ["job-1", "r1", "deny"],
      flags: { scope: "session", option: "o2", text: "no, not that" },
    })
  })

  test("start takes the agent with --agent, and the model, title and worktree; auto is the default agent", () => {
    expect(
      parseJobsArgs(["start", "fix the test", "--agent", "claude", "--model", "m1", "--title", "fix", "--worktree"]),
    ).toMatchObject({ action: "start", args: ["fix the test"], flags: { agent: "claude", model: "m1", title: "fix", worktree: true } })
    expect(parseJobsArgs(["start", "x", "--agent", "auto"]).flags.agent).toBeUndefined()
  })

  test("list takes --all, usage takes --fresh, plan takes --agent and --model", () => {
    expect(parseJobsArgs(["list", "--all"]).flags.all).toBe(true)
    expect(parseJobsArgs(["list", "--agents"]).agents).toBe(true)
    expect(parseJobsArgs(["usage", "claude", "--fresh"]).flags.fresh).toBe(true)
    expect(parseJobsArgs(["plan", "a big change", "--agent", "codex", "--model", "m2"])).toMatchObject({
      action: "plan",
      flags: { agent: "codex", model: "m2" },
    })
  })

  test("send takes --mode steer or queue; the permission modes stay for the others", () => {
    expect(parseJobsArgs(["send", "job-1", "also this", "--mode", "steer"])).toMatchObject({
      action: "send",
      args: ["job-1", "also this"],
      flags: { mode: "steer" },
    })
    expect(() => parseJobsArgs(["send", "job-1", "x", "--mode", "auto"])).toThrow("steer or queue")
    expect(() => parseJobsArgs(["run", "claude", "x", "--mode", "steer"])).toThrow("--mode takes one of")
  })

  test("--stdin reads the requests; --yes is read by the command (service install and remove need it)", () => {
    expect(parseJobsArgs(["--stdin"]).action).toBe("stdin")
    expect(parseJobsArgs(["list", "--yes"]).yes).toBe(true)
    expect(parseJobsArgs(["list"]).yes).toBe(false)
  })

  test("a value flag without its value is a usage error", () => {
    expect(() => parseJobsArgs(["answer", "job-1", "r1", "allow", "--text"])).toThrow("--text needs a value after it")
  })
})

describe("the network level and the session forks", () => {
  test("--network takes off, service or full, and a start sends the level it names", async () => {
    expect(parseJobsArgs(["run", "claude", "x", "--network", "full"]).flags.network).toBe("full")
    expect(() => parseJobsArgs(["run", "claude", "x", "--network", "all"])).toThrow("--network takes off, service or full")
    const calls: Array<[string, unknown]> = []
    const { value } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "x", "--network", "off"], value)).toBe(0)
    const start = calls.find(([method]) => method === "job.start")
    expect((start?.[1] as { policy: { network: string } }).policy.network).toBe("off")
  })

  test("a start without --network sends the setting, which is service by default", async () => {
    const calls: Array<[string, unknown]> = []
    const { value } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "x"], value)).toBe(0)
    const start = calls.find(([method]) => method === "job.start")
    expect((start?.[1] as { policy: { network: string } }).policy.network).toBe("service")
  })

  test("--fork and --take go with --session <id>", () => {
    expect(() => parseJobsArgs(["run", "claude", "x", "--fork"])).toThrow("Use --fork together with --session <id>")
    expect(() => parseJobsArgs(["run", "claude", "x", "--pick", "--take"])).toThrow("Use --take together with --session <id>")
    expect(parseJobsArgs(["run", "claude", "x", "--session", "s-1", "--take"]).sessionMode).toBe("take")
    expect(parseJobsArgs(["run", "claude", "x", "--session", "s-1", "--fork"]).sessionMode).toBe("fork")
  })
})

describe("only the user at a terminal answers or widens a network", () => {
  test("answer and --network full are refused when stdin is not a terminal, before any call", async () => {
    const calls: Array<[string, unknown]> = []
    const value = deps(fakeClient(calls), false)
    expect(await runJobs(["answer", "job-1", "r1", "allow"], value.value)).toBe(2)
    expect(await runJobs(["run", "claude", "x", "--network", "full"], value.value)).toBe(2)
    expect(value.err.join("\n")).toContain("needs a terminal")
    expect(calls).toEqual([])
  })

  test("the check is one function of the words and the terminal", () => {
    const answer = parseJobsArgs(["answer", "job-1", "r1", "allow"])
    expect(refusalOf(answer, false)).toContain("needs a terminal")
    expect(refusalOf(answer, true)).toBeUndefined()
    const full = parseJobsArgs(["start", "x", "--network", "full"])
    expect(refusalOf(full, false)).toContain("--network full")
    expect(refusalOf(parseJobsArgs(["run", "claude", "x", "--network", "off"]), false)).toBeUndefined()
    expect(refusalOf(parseJobsArgs(["list"]), false)).toBeUndefined()
  })
})

describe("readable usage and plan output", () => {
  test("usage and plan print plain text, and agent text loses its control characters", () => {
    const usage = show("usage", {
      reports: [
        { agent: "claude", windows: [{ name: "5h\u001b]52;c\u0007", percent_left: 80, resets_at: null, minutes: null, model: null }], fetched: Date.now(), source: "live", note: null },
      ],
      costs: null,
    } as never)
    expect(usage).toContain("80% left")
    expect(usage).not.toContain("{")
    expect(usage).not.toContain("\u001b")
    const plan = show("plan", { agent: "codex", model: "m2", effort: null, reason: "Most quota left", others: [] } as never)
    expect(plan).toBe("codex m2: Most quota left")
  })
})

describe("pause words", () => {
  test("pause writes the pause; unpause is refused without a terminal and writes nothing", async () => {
    const writes: boolean[] = []
    const pause = { read: async () => ({ paused: false }), write: async (paused: boolean) => (writes.push(paused), { paused }) }
    const { value, out } = deps(fakeClient([]))
    expect(await runPauseAction("pause", { ...value, pause })).toBe(0)
    expect(out.join("\n")).toContain("paused: no new job starts")
    expect(await runPauseAction("unpause", { ...value, pause })).toBe(2)
    expect(writes).toEqual([true])
  })

  test("pause and unpause hold the backend queue; an unpause the backend refuses keeps the pause", async () => {
    const writes: boolean[] = []
    const pause = { read: async () => ({ paused: false }), write: async (paused: boolean) => (writes.push(paused), { paused }) }
    const queued: boolean[] = []
    const queue = async (paused: boolean) => (queued.push(paused), paused ? undefined : "The agent backend refused the pause from here.")
    const { value, err } = deps(fakeClient([]))
    expect(await runPauseAction("pause", { ...value, isTerminal: true, pause, queue })).toBe(0)
    expect(await runPauseAction("unpause", { ...value, isTerminal: true, pause, queue })).toBe(1)
    expect(queued).toEqual([true, false])
    expect(writes).toEqual([true])
    expect(err.join("\n")).toContain("refused the pause")
  })

  test("a start is refused while paused, and no backend call is made", async () => {
    const calls: Array<[string, unknown]> = []
    const pause = { read: async () => ({ paused: true, since: "t" }), write: async (paused: boolean) => ({ paused }) }
    const { value, err } = deps(fakeClient(calls))
    expect(await runJobs(["run", "claude", "fix it"], { ...value, pause })).toBe(1)
    expect(err.join("\n")).toContain("paused since t")
    expect(calls).toEqual([])
  })
})
