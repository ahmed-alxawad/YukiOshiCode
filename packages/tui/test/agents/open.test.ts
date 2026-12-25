import { describe, expect, test } from "bun:test"
import { planOpen } from "../../src/agents/open"

const agents = [
  { kind: "claude", program: "/usr/bin/claude" },
  { kind: "codex", program: undefined, problem: "codex is not signed in" },
  { kind: "antigravity", program: "/usr/bin/agy" },
] as any[]

const job = (overrides: Record<string, unknown>) =>
  ({
    id: "j1",
    agent: "claude",
    state: "idle",
    cwd: "/work/project",
    worktree: undefined,
    native_session_id: "sess-1",
    ...overrides,
  }) as any

describe("open plan", () => {
  test("resumes a finished Claude job in its session, in its worktree when it has one", () => {
    expect(planOpen({ target: "j1", jobs: [job({ worktree: "/work/wt" })], agents, directory: "/d" })).toEqual({
      ok: true,
      label: "Claude Code job j1",
      program: "/usr/bin/claude",
      args: ["--resume=sess-1"],
      cwd: "/work/wt",
    })
  })

  test("resumes a Codex job with its own subcommand", () => {
    const codex = [{ kind: "codex", program: "/usr/bin/codex" }] as any[]
    const plan = planOpen({ target: "j1", jobs: [job({ agent: "codex" })], agents: codex, directory: "/d" })
    expect(plan).toMatchObject({ ok: true, program: "/usr/bin/codex", args: ["resume", "sess-1"], cwd: "/work/project" })
  })

  test("refuses while a turn is running, so one session has one driver", () => {
    for (const state of ["starting", "working", "waiting"]) {
      const plan = planOpen({ target: "j1", jobs: [job({ state })], agents, directory: "/d" })
      expect(plan).toEqual({ ok: false, message: `Claude Code job j1 is ${state === "waiting" ? "waiting for an answer" : state}. Stop it or wait, then open it.` })
    }
  })

  test("refuses a job with no session, and one whose agent cannot resume here", () => {
    expect(planOpen({ target: "j1", jobs: [job({ native_session_id: undefined })], agents, directory: "/d" })).toEqual({
      ok: false,
      message: "Claude Code job j1 has no agent session to resume yet.",
    })
    expect(planOpen({ target: "j1", jobs: [job({ agent: "antigravity" })], agents, directory: "/d" })).toEqual({
      ok: false,
      message: "Antigravity cannot resume a job in its own terminal yet.",
    })
  })

  test("refuses when the program is missing and says why", () => {
    expect(planOpen({ target: "%codex", jobs: [], agents, directory: "/d" })).toEqual({
      ok: false,
      message: "No job or agent called \"%codex\". Open %jobs to see the jobs.",
    })
    expect(planOpen({ target: "codex", jobs: [], agents, directory: "/d" })).toEqual({
      ok: false,
      message: "Codex cannot start: codex is not signed in.",
    })
  })

  test("an agent name opens the agent fresh, in the project folder", () => {
    expect(planOpen({ target: "claude", jobs: [], agents, directory: "/d" })).toEqual({
      ok: true,
      label: "Claude Code",
      program: "/usr/bin/claude",
      args: [],
      cwd: "/d",
    })
    expect(planOpen({ target: "agy", jobs: [], agents, directory: "/d" })).toMatchObject({
      ok: true,
      program: "/usr/bin/agy",
      args: [],
    })
  })

  test("an unknown target says how to find the jobs", () => {
    expect(planOpen({ target: "nope", jobs: [], agents, directory: "/d" })).toEqual({
      ok: false,
      message: 'No job or agent called "nope". Open %jobs to see the jobs.',
    })
  })
})
