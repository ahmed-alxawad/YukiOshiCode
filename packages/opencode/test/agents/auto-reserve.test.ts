import { describe, expect, test } from "bun:test"
import type { Plan } from "@yukioshi/agents"
import { Effect } from "effect"
import { run, type RunContext } from "../../src/agents/run"
import { parseRequest } from "../../src/agents/request"
import { parseSettings } from "../../src/agents/settings"
import { job, standIn } from "./stand-in"

// The reserve of the user's settings must also hold for a job whose agent is auto: the plan that
// picks the agent gets it, because the backend's own choice does not know it.

const settings = () => {
  const parsed = parseSettings({ reserve_percent: 25 })
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

const contextFor = (client: RunContext["client"]): RunContext => ({
  client,
  directory: "/project",
  settings: settings(),
  policyFor: () => Effect.succeed({ access: "project", network: false, rules: [] }),
})

const plan: Plan = { agent: "codex", model: "small", effort: null, reason: "most quota left", others: [] }

describe("automatic agent choice", () => {
  test("a job with agent auto is planned with the reserve and started with the agent chosen", async () => {
    const { client, calls } = standIn({ "plan.preview": plan, "job.start": job({ id: "job-2" }) })
    const checked = await Effect.runPromise(parseRequest({ action: "start", prompt: "fix it" }))
    await Effect.runPromise(run(contextFor(client), checked))
    const planned = calls.find((call) => call.method === "plan.preview")?.params as { reserve: Record<string, number> }
    expect(planned.reserve).toEqual({ claude: 25, codex: 25, antigravity: 25, opencode: 25 })
    const started = calls.find((call) => call.method === "job.start")?.params as { agent: string; model: string | null }
    expect(started.agent).toBe("codex")
    expect(started.model).toBe("small")
  })

  test("a job with a named agent is not planned", async () => {
    const { client, calls } = standIn({ "job.start": job({ id: "job-3" }) })
    const checked = await Effect.runPromise(parseRequest({ action: "start", prompt: "fix it", agent: "claude" }))
    await Effect.runPromise(run(contextFor(client), checked))
    expect(calls.map((call) => call.method)).toEqual(["job.start"])
  })
})
