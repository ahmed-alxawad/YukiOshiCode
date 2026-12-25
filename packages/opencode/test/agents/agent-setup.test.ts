import { describe, expect, test } from "bun:test"
import { parseSettings } from "../../src/agents/settings"
import { setupOf } from "../../src/server/routes/instance/httpapi/handlers/agent-setup"

function settingsOf(input: Parameters<typeof parseSettings>[0]) {
  const parsed = parseSettings(input)
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

describe("agent job setup", () => {
  test("carries the switch, reserve and limits of the agents setting", () => {
    const settings = settingsOf({
      enabled: false,
      reserve_percent: 20,
      limits: { minutes: 5, turns: 3, cost_usd: 1.5 },
    })
    const setup = setupOf(settings, [], "manual")
    expect(setup.enabled).toBe(false)
    expect(setup.reservePercent).toBe(20)
    expect(setup.limits).toEqual({ minutes: 5, turns: 3, costUsd: 1.5 })
  })

  test("a deny rule of the user reaches the policy of the job", () => {
    const rules = [{ permission: "bash", pattern: "git push", action: "deny" as const }]
    const setup = setupOf(settingsOf(undefined), rules, "manual")
    expect(setup.policy.rules).toContainEqual({ action: "command", pattern: "git push", effect: "deny" })
  })

  test("plan mode makes the job read only", () => {
    const setup = setupOf(settingsOf(undefined), [], "plan")
    expect(setup.policy.access).toBe("read_only")
  })
})
