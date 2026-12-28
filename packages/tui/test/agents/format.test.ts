import { describe, expect, test } from "bun:test"
import { formatPlan, formatResetIn, formatWindow } from "../../src/agents/format"
import { noticeForState } from "../../src/agents/notices"

const NOW = Date.UTC(2026, 11, 25, 12, 0)
const MINUTE = 60_000

describe("agent formatting", () => {
  test("reset times are short and never negative", () => {
    expect(formatResetIn(undefined, NOW)).toBe("reset time unknown")
    expect(formatResetIn(null, NOW)).toBe("reset time unknown")
    expect(formatResetIn(NOW - MINUTE, NOW)).toBe("resets now")
    expect(formatResetIn(NOW + 30 * MINUTE, NOW)).toBe("resets in 30m")
    expect(formatResetIn(NOW + 130 * MINUTE, NOW)).toBe("resets in 2h 10m")
    expect(formatResetIn(NOW + 75 * 60 * MINUTE, NOW)).toBe("resets in 3d 3h")
  })

  test("a usage window says what is left, and for which model", () => {
    expect(
      formatWindow(
        { name: "5 hours", percent_left: 62.4, resets_at: NOW + 60 * MINUTE, minutes: 300, model: null },
        NOW,
      ),
    ).toBe("5 hours: 62% left, resets in 1h 0m")
    expect(
      formatWindow({ name: "week", percent_left: 0, resets_at: null, minutes: 10080, model: "Gemini Pro" }, NOW),
    ).toBe("week (Gemini Pro): 0% left, reset time unknown")
  })

  test("a plan names the choice, the reason and the agents not picked", () => {
    const text = formatPlan({
      agent: "claude",
      model: "sonnet",
      effort: "high",
      reason: "Most quota before the reset.",
      others: [
        { agent: "codex", percent_left: 4, why_not: "Little quota left." },
        { agent: "antigravity", percent_left: null, why_not: "Not signed in." },
      ],
    })
    expect(text).toBe(
      [
        "Claude Code with sonnet (high effort)",
        "Most quota before the reset.",
        "Not Codex (4% left): Little quota left.",
        "Not Antigravity: Not signed in.",
      ].join("\n"),
    )
  })

  test("notices are for the states that need the user, and nothing else", () => {
    const job = { id: "j2", agent: "codex" } as any
    expect(noticeForState(job, "working")).toBeUndefined()
    expect(noticeForState(job, "queued")).toBeUndefined()
    expect(noticeForState(job, "idle")?.message).toBe("Codex job j2 is idle.")
    expect(noticeForState(job, "done")?.variant).toBe("success")
    expect(noticeForState(job, "failed")?.variant).toBe("error")
    expect(noticeForState(job, "stopped")?.message).toBe("Codex job j2 is stopped.")
    expect(noticeForState(job, "waiting")?.message).toBe("Codex job j2 is waiting. Open %jobs to answer.")
  })
})
