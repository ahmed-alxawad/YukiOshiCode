import { describe, expect, test } from "bun:test"
import { endJob, planOpen } from "../../src/agents/open"
import { fakeClient } from "./fake-client"
import { jobStateLabel } from "../../src/agents/format"

const agents = [
  { kind: "claude", program: "/usr/bin/claude" },
  { kind: "codex", program: undefined, problem: "codex is not signed in" },
  { kind: "antigravity", program: "/usr/bin/agy" },
] as any[]

const job = (overrides: Record<string, unknown>) =>
  ({
    id: "j1",
    agent: "claude",
    state: "done",
    cwd: "/work/project",
    worktree: undefined,
    native_session_id: "sess-1",
    ...overrides,
  }) as any

describe("open plan", () => {
  test("resumes a finished Claude job in its session, in its worktree when it has one", () => {
    expect(planOpen({ target: "j1", jobs: [job({ worktree: "/work/wt" })], agents, directory: "/d" })).toEqual({
      ok: true,
      program: "/usr/bin/claude",
      args: ["--resume=sess-1"],
      cwd: "/work/wt",
    })
  })

  test("resumes a Codex job with its own subcommand", () => {
    const codex = [{ kind: "codex", program: "/usr/bin/codex" }] as any[]
    const plan = planOpen({ target: "j1", jobs: [job({ agent: "codex" })], agents: codex, directory: "/d" })
    expect(plan).toMatchObject({
      ok: true,
      program: "/usr/bin/codex",
      args: ["resume", "sess-1"],
      cwd: "/work/project",
    })
  })

  test("refuses a job that has not ended, so one session has one driver", () => {
    for (const state of ["queued", "starting", "working", "waiting", "held"]) {
      const plan = planOpen({ target: "j1", jobs: [job({ state })], agents, directory: "/d" })
      expect(plan).toEqual({
        ok: false,
        message: `Claude Code job j1 is ${jobStateLabel(state as any)}. Open it after it has ended, so that its agent lets go of the session.`,
      })
    }
  })

  test("an idle job is stopped first, so that its session has no driver", () => {
    expect(planOpen({ target: "j1", jobs: [job({ state: "idle" })], agents, directory: "/d" })).toMatchObject({
      ok: true,
      stopJob: "j1",
      args: ["--resume=sess-1"],
    })
  })

  test("opens a job that has failed or was stopped", () => {
    for (const state of ["failed", "stopped"]) {
      expect(planOpen({ target: "j1", jobs: [job({ state })], agents, directory: "/d" })).toMatchObject({ ok: true })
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
      message: 'No job or agent called "%codex". Open %jobs to see the jobs.',
    })
    expect(planOpen({ target: "codex", jobs: [], agents, directory: "/d" })).toEqual({
      ok: false,
      message: "Codex cannot start: codex is not signed in.",
    })
  })

  test("an agent name opens the agent fresh, in the project folder", () => {
    expect(planOpen({ target: "claude", jobs: [], agents, directory: "/d" })).toEqual({
      ok: true,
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

describe("ending a job before it is opened", () => {
  const info = (state: string) => ({ id: "j1", state })

  test("stops the job and waits until it has ended", async () => {
    let waits = 0
    const client = fakeClient({
      "job.stop": () => info("working"),
      "job.wait": () => {
        waits += 1
        return [info(waits === 1 ? "working" : "stopped")]
      },
    })
    await endJob(client as any, "j1")
    expect(client.calls.map((call) => call.method)).toEqual(["job.stop", "job.wait", "job.wait"])
  })

  test("gives up when the job has not ended in time, and says so", async () => {
    const client = fakeClient({ "job.stop": () => info("working"), "job.wait": () => [info("working")] })
    await expect(endJob(client as any, "j1", { timeoutMs: 0 })).rejects.toThrow("has not ended yet")
  })
})
