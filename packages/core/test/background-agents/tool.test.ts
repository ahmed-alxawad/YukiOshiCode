import { describe, expect, test } from "bun:test"
import { Effect, Exit, Schema } from "effect"
import { call, gate, Parameters } from "../../src/tool/plugin/background-agents"
import { policyOf } from "../../src/background-agents/setup"
import type { Interface } from "../../src/background-agents/interface"
import { PLAN_REFUSAL } from "../../src/permission/mode"
import { ToolFailure } from "@yukioshi/ai/effect"

// A service that records the calls and answers with a job.
function fakeService() {
  const calls: string[] = []
  const service = new Proxy({} as Record<string, unknown>, {
    get: (_target, name: string) => (...args: unknown[]) => {
      calls.push(`${name}(${args.map((arg) => (typeof arg === "string" ? arg : JSON.stringify(arg))).join(",")})`)
      return Effect.succeed({ id: "job-1", state: "running" })
    },
  }) as unknown as Interface
  return { service, calls }
}

const noPolicy = { access: "read_only" as const, rules: [] }
const allow = () => Effect.void

describe("agents tool routing", () => {
  test("stop needs a job id and calls the service with it", async () => {
    const { service, calls } = fakeService()
    await Effect.runPromise(call(service, { action: "stop", job: "job-1" }, noPolicy, allow))
    expect(calls).toEqual(["stop(job-1)"])
  })

  test("send defaults to steer, and a missing message fails before the service is called", async () => {
    const { service, calls } = fakeService()
    await Effect.runPromise(call(service, { action: "send", job: "job-1", prompt: "go on" }, noPolicy, allow))
    expect(calls[0]).toStartWith("send(job-1,go on,steer,")
    const exit = await Effect.runPromiseExit(call(service, { action: "send", job: "job-1" }, noPolicy, allow))
    expect(Exit.isFailure(exit)).toBe(true)
    expect(calls.length).toBe(1)
  })

  test("a refused gate stops the call before the service", async () => {
    const { service, calls } = fakeService()
    const refuse = () => Effect.fail(new ToolFailure({ message: "no" }))
    const exit = await Effect.runPromiseExit(call(service, { action: "stop", job: "job-1" }, noPolicy, refuse))
    expect(Exit.isFailure(exit)).toBe(true)
    expect(calls).toEqual([])
  })

  test("wait caps the seconds at 300", async () => {
    const { service, calls } = fakeService()
    await Effect.runPromise(call(service, { action: "wait", jobs: ["job-1"], seconds: 9999 }, noPolicy, allow))
    expect(calls[0]).toContain("300")
  })

  test("the parameters refuse an action outside the five", () => {
    expect(() => Schema.decodeUnknownSync(Parameters)({ action: "answer" })).toThrow()
  })
})

describe("agents tool permission by mode", () => {
  // A permission stand-in that records which check was asked.
  function recorder() {
    const asked: string[] = []
    const record = (name: string) => (input: { resources: string[] }) => {
      asked.push(`${name}:${input.resources[0]}`)
      return Effect.void
    }
    return { asked, permission: { assert: record("assert"), assertNotDenied: record("notDenied") } as never }
  }
  const invocation = { sessionID: "ses_1", agent: "build", source: { type: "tool", messageID: "m", id: "c" } } as never

  for (const mode of ["manual", "auto", "auto-all", "review"] as const) {
    test(`${mode}: start, send and stop ask the permission service`, async () => {
      const { asked, permission } = recorder()
      for (const action of ["start", "send", "stop"] as const) {
        await Effect.runPromise(gate(permission, { action, mode, preview: "x", invocation }))
      }
      expect(asked).toEqual(["assert:start", "assert:send", "assert:stop"])
    })
  }

  test("plan: a new job may start under the rules, a send is refused with the plan text, stop is checked by the rules", async () => {
    const { asked, permission } = recorder()
    await Effect.runPromise(gate(permission, { action: "start", mode: "plan", preview: "x", invocation }))
    const refused = await Effect.runPromiseExit(gate(permission, { action: "send", mode: "plan", preview: "x", invocation }))
    await Effect.runPromise(gate(permission, { action: "stop", mode: "plan", preview: "x", invocation }))
    expect(asked).toEqual(["notDenied:start", "notDenied:stop"])
    expect(Exit.isFailure(refused)).toBe(true)
    expect(JSON.stringify(refused)).toContain(PLAN_REFUSAL.slice(0, 20))
  })

  test("plan: the child's policy allows reads only, whatever the agent's rules say", () => {
    const policy = policyOf(
      [
        { action: "bash", resource: "*", effect: "allow" },
        { action: "edit", resource: "*", effect: "allow" },
        { action: "read", resource: "*", effect: "allow" },
      ],
      "plan",
      "service",
    )
    const effects = (policy.rules ?? []).filter((rule) => rule.action !== "read").map((rule) => rule.effect)
    expect(effects.length).toBeGreaterThan(0)
    expect(effects.every((effect) => effect === "deny")).toBe(true)
  })

  test("manual: the child's policy keeps an allow of the agent's rules as an allow only when it is plain", () => {
    const policy = policyOf([{ action: "read", resource: "*", effect: "allow" }], "manual", "service")
    expect((policy.rules ?? []).some((rule) => rule.action === "read" && rule.effect === "allow")).toBe(true)
  })
})

import { jobSetup } from "../../src/background-agents/setup"

describe("job setup for the TUI", () => {
  const settings = { enabled: true, reservePercent: 10, keepRunning: false, requireAgentSandbox: false, sandbox: true, vm: { engine: "off" as const }, envKeep: {}, maxRunning: 8, limits: { minutes: 60, turns: 50, costUsd: null }, programs: {}, network: "service" as const, allowHosts: [] }
  test("disabled when the backend program is missing or the project is untrusted", async () => {
    expect(jobSetup({ settings, available: false, trusted: true, mode: "manual", rules: [] }).enabled).toBe(false)
    expect(jobSetup({ settings, available: true, trusted: false, mode: "manual", rules: [] }).enabled).toBe(false)
    expect(jobSetup({ settings, available: true, trusted: true, mode: "manual", rules: [] }).enabled).toBe(true)
  })
  test("says why agents are blocked, so the TUI can tell the user what to do", () => {
    expect(jobSetup({ settings: { ...settings, enabled: false }, available: true, trusted: true, mode: "manual", rules: [] }).blocked).toBe("off")
    expect(jobSetup({ settings, available: false, trusted: true, mode: "manual", rules: [] }).blocked).toBe("no-backend")
    expect(jobSetup({ settings, available: true, trusted: false, mode: "manual", rules: [] }).blocked).toBe("untrusted")
    expect(jobSetup({ settings, available: true, trusted: true, mode: "manual", rules: [] }).blocked).toBeUndefined()
  })
})
