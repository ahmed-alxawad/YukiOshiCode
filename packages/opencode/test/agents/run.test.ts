import { describe, expect, test } from "bun:test"
import { Effect, Exit } from "effect"
import { run, type RunContext } from "../../src/agents/run"
import { parseRequest } from "../../src/agents/request"
import { parseSettings } from "../../src/agents/settings"
import { job, standIn } from "./stand-in"

const settings = () => {
  const parsed = parseSettings({ limits: { minutes: 15, turns: 4 } })
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

const contextFor = (client: RunContext["client"], directory = "/project"): RunContext => ({
  client,
  directory,
  settings: settings(),
  policyFor: () => Effect.succeed({ access: "project", network: false, rules: [] }),
})

const request = (input: unknown) => Effect.runPromise(parseRequest(input))

describe("agents requests", () => {
  test("start sends the policy and limits the program computed, never the caller's", async () => {
    const { client, calls } = standIn({ "job.start": job({ id: "job-9" }) })
    const checked = await request({ action: "start", prompt: "fix it", agent: "codex" })
    const result = await Effect.runPromise(run(contextFor(client), checked))
    expect(result).toMatchObject({ id: "job-9" })
    const spec = calls[0].params as { cwd: string; policy: unknown; limits: unknown; agent: string }
    expect(spec.cwd).toBe("/project")
    expect(spec.agent).toBe("codex")
    expect(spec.policy).toEqual({ access: "project", network: false, rules: [] })
    expect(spec.limits).toEqual({ minutes: 15, turns: 4, cost_usd: null })
  })

  test("a job outside the project is not reachable from here", async () => {
    const { client, calls } = standIn({ "job.get": job({ id: "job-2", cwd: "/elsewhere" }) })
    const checked = await request({ action: "stop", job: "job-2" })
    const outcome = await Effect.runPromiseExit(run(contextFor(client), checked))
    expect(Exit.isFailure(outcome)).toBe(true)
    expect(calls.map((call) => call.method)).toEqual(["job.get"])
  })

  test("a job in a subfolder of the project is reachable", async () => {
    const { client } = standIn({ "job.get": job({ cwd: "/project/packages/app" }), "job.stop": job() })
    const checked = await request({ action: "stop", job: "job-1" })
    const result = await Effect.runPromise(run(contextFor(client), checked))
    expect(result).toMatchObject({ id: "job-1" })
  })

  test("a folder that only shares the start of the name is not inside the project", async () => {
    const { client } = standIn({ "job.get": job({ cwd: "/project-two" }) })
    const checked = await request({ action: "result", job: "job-1" })
    const outcome = await Effect.runPromiseExit(run(contextFor(client), checked))
    expect(Exit.isFailure(outcome)).toBe(true)
  })

  test("wait checks every job id and passes the seconds on", async () => {
    const { client, calls } = standIn({ "job.get": job(), "job.wait": [job()] })
    const checked = await request({ action: "wait", jobs: ["job-1"], seconds: 30 })
    await Effect.runPromise(run(contextFor(client), checked))
    expect(calls.at(-1)).toEqual({ method: "job.wait", params: { jobs: ["job-1"], seconds: 30 } })
  })
})

describe("agents request checks", () => {
  test("a field the program fills in is refused", async () => {
    const outcome = await Effect.runPromiseExit(parseRequest({ action: "start", prompt: "x", policy: {} }))
    expect(Exit.isFailure(outcome)).toBe(true)
  })

  test("an unknown action is refused", async () => {
    const outcome = await Effect.runPromiseExit(parseRequest({ action: "delete_all" }))
    expect(Exit.isFailure(outcome)).toBe(true)
  })

  test("an empty prompt is refused", async () => {
    const outcome = await Effect.runPromiseExit(parseRequest({ action: "start", prompt: "" }))
    expect(Exit.isFailure(outcome)).toBe(true)
  })

  test("wait is capped at ten minutes", async () => {
    const outcome = await Effect.runPromiseExit(parseRequest({ action: "wait", jobs: ["a"], seconds: 601 }))
    expect(Exit.isFailure(outcome)).toBe(true)
  })
})
