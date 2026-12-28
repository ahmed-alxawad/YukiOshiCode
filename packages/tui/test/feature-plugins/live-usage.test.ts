import { describe, expect, test } from "bun:test"
import { apiUsageLines } from "../../src/feature-plugins/sidebar/api-line"
import { formatTokens, liveTotals, tokensPerSecond } from "../../src/feature-plugins/sidebar/live-stats"
import { summarize } from "@yukioshi/core/api-usage"

describe("live session numbers", () => {
  test("totals read in, out with reasoning, and cache read; missing counts read as zero", () => {
    expect(liveTotals({ input: 1200, output: 300, reasoning: 50, cache: { read: 800, write: 10 } })).toEqual({
      input: 1200,
      output: 350,
      cacheRead: 800,
    })
    expect(liveTotals(undefined)).toEqual({ input: 0, output: 0, cacheRead: 0 })
  })

  test("speed comes from the latest finished step, timed from its first streamed token", () => {
    const messages = [
      { type: "user", time: { created: 0 } },
      { type: "assistant", time: { created: 1_000, firstToken: 2_000, completed: 4_000 }, tokens: { output: 100, reasoning: 0 } },
      { type: "assistant", time: { created: 5_000, completed: 9_000 }, tokens: { output: 150, reasoning: 50 } },
      { type: "assistant", time: { created: 10_000 }, tokens: { output: 999, reasoning: 0 } },
    ]
    expect(tokensPerSecond(messages)).toBe(50)
  })

  test("no speed without a finished step, timing, or output", () => {
    expect(tokensPerSecond([])).toBeUndefined()
    expect(tokensPerSecond([{ type: "assistant", time: { created: 1, completed: 1 }, tokens: { output: 5, reasoning: 0 } }])).toBeUndefined()
    expect(tokensPerSecond([{ type: "assistant", time: { created: 1, completed: 9 }, tokens: { output: 0, reasoning: 0 } }])).toBeUndefined()
  })

  test("compact token counts", () => {
    expect(formatTokens(842)).toBe("842")
    expect(formatTokens(12_400)).toBe("12.4K")
  })
})

describe("API line in the sidebar", () => {
  const now = new Date(2026, 11, 27, 18, 30).getTime()

  test("shows today, and week and month only when they have usage", () => {
    const today = summarize(
      [{ id: "a", time: now, providerID: "anthropic", modelID: "m", billing: "api", tokens: { input: 1, output: 1, reasoning: 0, cacheRead: 0, cacheWrite: 0 }, reportedCost: 0.84 }],
      now,
      () => undefined,
    )
    expect(apiUsageLines(today)).toEqual(["API today $0.84", "API week $0.84", "API month $0.84"])
    expect(apiUsageLines(summarize([], now, () => undefined))).toEqual(["API today $0.00"])
    expect(apiUsageLines(undefined)).toEqual([])
  })

  test("an unpriced model reads unknown, not zero", () => {
    const summary = summarize(
      [{ id: "b", time: now, providerID: "newco", modelID: "x", billing: "api", tokens: { input: 1, output: 0, reasoning: 0, cacheRead: 0, cacheWrite: 0 } }],
      now,
      () => undefined,
    )
    expect(apiUsageLines(summary)[0]).toBe("API today unknown")
  })
})
