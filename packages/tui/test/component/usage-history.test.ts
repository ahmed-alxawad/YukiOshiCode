import { describe, expect, test } from "bun:test"
import {
  formatSessionUsage,
  formatUsageHistory,
  loadUsageHistory,
  sessionUsageSummary,
  usageHistoryPeriods,
  type UsageHistoryClient,
} from "../../src/component/usage-history"

const stats = (input: number, cacheRead: number, cost: number) => ({
  cost,
  tokens: { input, output: 10, reasoning: 0, cache: { read: cacheRead, write: 0 } },
}) as never

describe("usageHistoryPeriods", () => {
  test("starts today at local midnight and covers 7 and 30 rolling days", () => {
    const now = new Date(2026, 11, 25, 15, 30)
    const [today, week, month] = usageHistoryPeriods(now)
    expect(today!.label).toBe("Today")
    expect(today!.from).toBe(new Date(2026, 11, 25).getTime())
    expect(now.getTime() - week!.from).toBe(7 * 24 * 60 * 60 * 1000)
    expect(now.getTime() - month!.from).toBe(30 * 24 * 60 * 60 * 1000)
  })
})

describe("loadUsageHistory", () => {
  test("asks the server once per period and keeps the period order", async () => {
    const asked: number[] = []
    const client: UsageHistoryClient = {
      api: {
        experimental: {
          session: {
            stats: async (input) => {
              asked.push(input.from)
              return stats(90, 10, asked.length)
            },
          },
        },
      },
    }
    const rows = await loadUsageHistory(client, new Date(2026, 11, 25, 12), "UTC")
    expect(rows.map((row) => row.label)).toEqual(["Today", "Last 7 days", "Last 30 days"])
    expect(asked).toHaveLength(3)
    expect(rows[2]).toEqual({ label: "Last 30 days", cost: 3, tokens: 110, cacheRate: 10 })
  })
})

describe("formatUsageHistory", () => {
  test("shows cost, compact tokens and the cache rate when there was one", () => {
    expect(formatUsageHistory({ label: "Today", cost: 1.5, tokens: 12_000, cacheRate: 75 })).toBe(
      "$1.50 · 12K tokens · cache 75%",
    )
    expect(formatUsageHistory({ label: "Today", cost: 0, tokens: 5 })).toBe("$0.00 · 5 tokens")
  })
})

describe("sessionUsageSummary", () => {
  test("sums the assistant messages and ignores the user ones", () => {
    const messages = [
      { type: "user" },
      { type: "assistant", model: { id: "a", providerID: "p" }, tokens: { input: 5, output: 2, reasoning: 0, cache: { read: 3, write: 0 } }, cost: 0.5 },
      { type: "assistant", model: { id: "b", providerID: "p" }, tokens: { input: 1, output: 1, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.25 },
    ] as never
    expect(sessionUsageSummary(messages)).toEqual({ model: "b", input: 6, output: 3, cached: 3, cost: 0.75 })
  })

  test("is zero for a session with no assistant message yet", () => {
    expect(sessionUsageSummary([{ type: "user" }] as never)).toEqual({ input: 0, output: 0, cached: 0, cost: 0 })
  })
})

describe("formatSessionUsage", () => {
  test("lists input, output, cached tokens and the cost", () => {
    expect(formatSessionUsage({ input: 12_000, output: 900, cached: 3_000, cost: 0.5, model: "m" })).toBe(
      "12K in · 900 out · 3K cached · $0.50",
    )
  })
})
