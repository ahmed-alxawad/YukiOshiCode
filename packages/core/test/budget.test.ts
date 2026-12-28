import { describe, expect, test } from "bun:test"
import { effective, evaluate, usageTotals } from "@yukioshi/core/budget"

const zero = { cost: 0, tokens: 0 }

describe("spending limits", () => {
  test("totals a session with its subagents, and rows by period", () => {
    const rows = [
      { id: "root", cost: 2, tokens: { input: 2, output: 3, reasoning: 1 }, time: { created: 1, updated: 100 } },
      {
        id: "child",
        parentID: "root",
        cost: 1,
        tokens: { input: 4, output: 5, reasoning: 0 },
        time: { created: 1, updated: 100 },
      },
      { id: "old", cost: 9, tokens: { input: 9, output: 0, reasoning: 0 }, time: { created: 1, updated: 1 } },
    ]
    expect(usageTotals(rows, undefined, "root")).toEqual({ cost: 3, tokens: 15 })
    expect(usageTotals(rows, 50)).toEqual({ cost: 3, tokens: 15 })
  })

  test("warns once at 80 percent and refuses at 100 percent", () => {
    const warned = new Set<string>()
    const config = { session: 10, tokens: { session: 100 } }
    const used = { cost: 8, tokens: 80 }
    const first = evaluate({ config, session: used, daily: used, monthly: used, warned })
    expect(first.allowed).toBe(true)
    expect(first.warning).toContain("80%")
    expect(evaluate({ config, session: used, daily: used, monthly: used, warned }).warning).toBeUndefined()

    const over = { cost: 10, tokens: 10 }
    const refused = evaluate({ config, session: over, daily: zero, monthly: zero, warned })
    expect(refused.allowed).toBe(false)
    expect(refused.exceeded).toContain("Session budget")
    expect(refused.exceeded).toContain("budget.session")
  })

  test("uses token limits when set and ignores unset limits", () => {
    const warned = new Set<string>()
    const tokens = { cost: 0, tokens: 500 }
    expect(evaluate({ config: { tokens: { daily: 500 } }, session: zero, daily: tokens, monthly: zero, warned })).toEqual({
      allowed: false,
      exceeded: expect.stringContaining("budget.tokens.daily"),
      usage: zero,
    })
    expect(evaluate({ config: undefined, session: tokens, daily: tokens, monthly: tokens, warned }).allowed).toBe(true)
  })

  test("a project document can only tighten the user's limits", () => {
    const doc = (budget: Record<string, unknown>) => ({ type: "document", info: { budget } }) as never
    expect(effective([doc({ session: 5 }), doc({ session: 9, daily: 3 })])).toEqual({ session: 5, daily: 3 })
    expect(effective([doc({ session: 5 }), doc({ session: 2 })])).toEqual({ session: 2 })
    expect(effective([{ type: "document", info: {} } as never])).toBeUndefined()
  })
})
