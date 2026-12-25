import { describe, expect, test } from "bun:test"
import { ConfigV2Compat } from "../../src/config/v2-compat"
import { parseSettings } from "../../src/agents/settings"

describe("agents settings", () => {
  test("on by default, with the documented defaults", () => {
    const parsed = parseSettings(undefined)
    expect(parsed).toEqual({
      ok: true,
      value: {
        enabled: true,
        reservePercent: 10,
        keepRunning: false,
        maxRunning: 8,
        limits: { minutes: 60, turns: 50, costUsd: null },
        programs: {},
      },
    })
  })

  test("turns off with enabled false", () => {
    const parsed = parseSettings({ enabled: false })
    expect(parsed.ok && parsed.value.enabled).toBe(false)
  })

  test("a reserve outside 0 to 100 is refused with a sentence for the user", () => {
    const parsed = parseSettings({ reserve_percent: 120 })
    expect(parsed.ok).toBe(false)
    if (!parsed.ok) expect(parsed.message).toContain("reserve_percent must be between 0 and 100")
  })

  test("a program for an unknown agent is refused", () => {
    const parsed = parseSettings({ programs: { gemini: "gemini" } })
    expect(parsed.ok).toBe(false)
    if (!parsed.ok) expect(parsed.message).toContain('unknown agent "gemini"')
  })

  test("programs and limits are read", () => {
    const parsed = parseSettings({
      programs: { claude: "/opt/claude" },
      limits: { max_running: 2, minutes: 15, turns: 5, cost_usd: 1.5 },
    })
    expect(parsed).toEqual({
      ok: true,
      value: {
        enabled: true,
        reservePercent: 10,
        keepRunning: false,
        maxRunning: 2,
        limits: { minutes: 15, turns: 5, costUsd: 1.5 },
        programs: { claude: "/opt/claude" },
      },
    })
  })
})

describe("agents settings in the configuration", () => {
  test("settings and agent definitions can share the agents key", () => {
    const result = ConfigV2Compat.lower({ agents: { enabled: false, reviewer: { system: "Review" } } }, "test")
    const value = result.value as { agents?: unknown; agent?: unknown }
    expect(value.agents).toEqual({ enabled: false })
    expect(value.agent).toEqual({ reviewer: expect.objectContaining({ prompt: "Review" }) })
  })
})
