import { describe, expect, test } from "bun:test"
import { endJob, handOver, planOpen, startProblem } from "../../src/agents/open"
import { fakeClient, type FakeClient } from "./fake-client"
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

const resumeCommand = { args: ["--resume", "sess-1"], cwd: "/work/project" }
const backend = (command = resumeCommand) => fakeClient({ "job.resume_command": () => command }) as any

describe("open plan", () => {
  test("a finished job opens with the command the backend gives, in its worktree", async () => {
    const client = backend({ args: ["--resume", "sess-1"], cwd: "/work/wt" })
    expect(
      await planOpen({ target: "j1", jobs: [job({ worktree: "/work/wt" })], agents, directory: "/d", client }),
    ).toEqual({
      ok: true,
      label: "Claude Code job j1",
      program: "/usr/bin/claude",
      args: ["--resume", "sess-1"],
      cwd: "/work/wt",
    })
    expect(client.calls).toEqual([{ method: "job.resume_command", params: { job: "j1" } }])
  })

  test("the arguments of every agent come from the backend, not from the client", async () => {
    const client = backend({ args: ["--conversation", "sess-1"], cwd: "/work/project" })
    const plan = await planOpen({
      target: "j1",
      jobs: [job({ agent: "antigravity" })],
      agents,
      directory: "/d",
      client,
    })
    expect(plan).toMatchObject({ ok: true, program: "/usr/bin/agy", args: ["--conversation", "sess-1"] })
  })

  test("refuses a job that has not ended, so one session has one driver", async () => {
    for (const state of ["queued", "starting", "working", "waiting", "held"]) {
      const client = backend()
      const plan = await planOpen({ target: "j1", jobs: [job({ state })], agents, directory: "/d", client })
      expect(plan).toEqual({
        ok: false,
        message: `Claude Code job j1 is still ${jobStateLabel(state as any)}. Wait until it ends, or stop it in %jobs, then open it.`,
      })
      expect(client.calls).toEqual([])
    }
  })

  test("an idle job is stopped first, so that its session has no driver", async () => {
    const plan = await planOpen({
      target: "j1",
      jobs: [job({ state: "idle" })],
      agents,
      directory: "/d",
      client: backend(),
    })
    expect(plan).toMatchObject({ ok: true, stopJob: "j1", args: ["--resume", "sess-1"] })
  })

  test("opens a job that has failed or was stopped", async () => {
    for (const state of ["done", "failed", "stopped"]) {
      const plan = await planOpen({ target: "j1", jobs: [job({ state })], agents, directory: "/d", client: backend() })
      expect(plan).toMatchObject({ ok: true })
    }
  })

  test("refuses a job with no session", async () => {
    const plan = await planOpen({
      target: "j1",
      jobs: [job({ native_session_id: undefined })],
      agents,
      directory: "/d",
      client: backend(),
    })
    expect(plan).toEqual({
      ok: false,
      message: "Claude Code job j1 has no agent session to resume yet. Start a new job instead.",
    })
  })

  test("refuses when the program is missing and says why", async () => {
    const client = backend()
    expect(await planOpen({ target: "%codex", jobs: [], agents, directory: "/d", client })).toEqual({
      ok: false,
      message: 'No job or agent called "%codex". Open %jobs to see the jobs.',
    })
    expect(await planOpen({ target: "codex", jobs: [], agents, directory: "/d", client })).toEqual({
      ok: false,
      message:
        "Codex cannot start: codex is not signed in. Fix that, or set its program under background_agents.programs in yukioshi.json, then try again.",
    })
  })

  test("an agent name opens the agent fresh, in the project folder", async () => {
    expect(await planOpen({ target: "claude", jobs: [], agents, directory: "/d", client: backend() })).toEqual({
      ok: true,
      label: "Claude Code",
      program: "/usr/bin/claude",
      args: [],
      cwd: "/d",
    })
    expect(await planOpen({ target: "agy", jobs: [], agents, directory: "/d", client: backend() })).toMatchObject({
      ok: true,
      program: "/usr/bin/agy",
      args: [],
    })
  })

  test("a backend refusal to give the command says what to do next", async () => {
    const client = fakeClient({
      "job.resume_command": () => {
        throw new Error("job j1 has not ended yet, so it cannot be opened");
      },
    }) as any
    expect(await planOpen({ target: "j1", jobs: [job({ state: "done" })], agents, directory: "/d", client })).toEqual({
      ok: false,
      message:
        "Claude Code job j1 cannot be opened: job j1 has not ended yet, so it cannot be opened Open %jobs to see its state, then try again.",
    })
  })

  test("an unknown target says how to find the jobs", async () => {
    expect(await planOpen({ target: "nope", jobs: [], agents, directory: "/d", client: backend() })).toEqual({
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

describe("a program and folder that cannot be used", () => {
  test("are reported in words, before anything is stopped", async () => {
    expect(await startProblem({ program: process.execPath, cwd: process.cwd() })).toBeUndefined()
    expect(await startProblem({ program: "/nonexistent/yukioshi-claude", cwd: process.cwd() })).toContain(
      "the program /nonexistent/yukioshi-claude is not there",
    )
    expect(await startProblem({ program: process.execPath, cwd: "/nonexistent/yukioshi-folder" })).toContain(
      "the folder /nonexistent/yukioshi-folder is not there",
    )
  })
})

describe("the hand-over of a job's terminal", () => {
  const plan = {
    ok: true as const,
    label: "Claude Code job j1",
    program: "/usr/bin/claude",
    args: ["--resume", "sess-1"],
    cwd: "/work/project",
    stopJob: "j1",
  }
  const stopped = (state = "stopped") => ({ id: "j1", state })
  const handlers = (overrides: Record<string, (params: any) => unknown> = {}) => ({
    "job.stop": () => stopped("working"),
    "job.wait": () => [stopped()],
    "job.resume": () => ({ id: "j1", state: "idle" }),
    ...overrides,
  })
  const policy = async () => ({ access: "work" }) as any
  const handing = (client: FakeClient, run: () => Promise<{ code: number | null; signal: any }>) =>
    handOver({ client: client as any, plan, policy, run: async () => run(), leaveDialog: () => {} })
  const methods = (client: any) => client.calls.map((call: any) => call.method)

  test("a program that exits with code 0 hands the job back to nobody: it stays stopped and no error shows", async () => {
    const client = fakeClient(handlers())
    expect(await handing(client, async () => ({ code: 0, signal: null }))).toEqual({ ok: true })
    expect(methods(client)).toEqual(["job.stop", "job.wait"])
  })

  test("a program that cannot start leaves the job idle again, so a message to it works, and says what to check", async () => {
    const client = fakeClient(handlers())
    const outcome = await handing(client, async () => {
      throw new Error("spawn /usr/bin/claude ENOENT")
    })
    expect(outcome).toEqual({
      ok: false,
      message:
        "Claude Code job j1 could not start in the terminal: spawn /usr/bin/claude ENOENT. The job is resumed, so a message to it works. Check that /usr/bin/claude runs in /work/project by hand, then open it again.",
    })
    expect(client.calls.at(-1)).toEqual({ method: "job.resume", params: { job: "j1", policy: { access: "work" } } })
  })

  test("a program that ends with an error is reported with its code, and the job is resumed", async () => {
    const client = fakeClient(handlers())
    const outcome = await handing(client, async () => ({ code: 1, signal: null }))
    expect(outcome).toMatchObject({ ok: false, message: expect.stringContaining("ended with exit code 1.") })
    expect(methods(client)).toEqual(["job.stop", "job.wait", "job.resume"])
  })

  test("a job that cannot be resumed says how to continue it", async () => {
    const client = fakeClient(handlers({ "job.resume": () => { throw new Error("job j1 has no agent session") } }))
    const outcome = await handing(client, async () => ({ code: 2, signal: null }))
    expect(outcome).toEqual({
      ok: false,
      message:
        "Claude Code job j1 ended with exit code 2. The job is stopped and could not be resumed: job j1 has no agent session Continue it with yukioshi jobs resume j1.",
    })
  })

  test("a job that was already ended is not resumed: it is as it was", async () => {
    const client = fakeClient(handlers())
    const outcome = await handOver({
      client: client as any,
      plan: { ...plan, stopJob: undefined },
      policy,
      run: async () => {
        throw new Error("spawn ENOENT")
      },
      leaveDialog: () => {},
    })
    expect(outcome).toMatchObject({ ok: false, message: expect.stringContaining("The job is as it was.") })
    expect(methods(client)).toEqual([])
  })

  test("a job that the backend will not stop is not handed over", async () => {
    const client = fakeClient(handlers({ "job.stop": () => { throw new Error("job j1 is busy") } }))
    let ran = false
    const outcome = await handOver({
      client: client as any,
      plan,
      policy,
      run: async () => {
        ran = true
        return { code: 0, signal: null }
      },
      leaveDialog: () => {},
    })
    expect(outcome).toEqual({ ok: false, message: "Claude Code job j1 was not opened: job j1 is busy" })
    expect(ran).toBe(false)
    expect(methods(client)).toEqual(["job.stop"])
  })

  test("a second confirm while the first hand-over runs starts no second program on the session", async () => {
    const client = fakeClient(handlers())
    let runs = 0
    let finish!: () => void
    const first = handOver({
      client: client as any,
      plan,
      policy,
      run: () => {
        runs += 1
        return new Promise((resolve) => {
          finish = () => resolve({ code: 0, signal: null })
        })
      },
      leaveDialog: () => {},
    })
    await new Promise((resolve) => setTimeout(resolve, 0))
    const second = await handing(client, async () => {
      runs += 1
      return { code: 0, signal: null }
    })
    expect(second).toEqual({ ok: false, message: "Claude Code job j1 is already being opened." })
    finish()
    expect(await first).toEqual({ ok: true })
    expect(runs).toBe(1)
  })
})
