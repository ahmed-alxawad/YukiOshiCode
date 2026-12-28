import { describe, expect, test } from "bun:test"
import type { UsageReport } from "@yukioshi/agents/types"
import { usageOptions } from "../../src/agents/usage-options"

const now = Date.UTC(2026, 11, 26, 12, 0)

const reports: UsageReport[] = [
  {
    agent: "claude",
    fetched: now,
    source: "fake usage file",
    note: null,
    windows: [
      { name: "5 hours", percent_left: 62.4, resets_at: now + 90 * 60_000, minutes: 300, model: null },
      { name: "week", percent_left: 80, resets_at: null, minutes: 10080, model: "fake-large" },
    ],
  },
  { agent: "codex", fetched: now, source: "fake cache", note: "Numbers are a day old.", windows: [] },
]

describe("usageOptions", () => {
  test("one option per window, titled with the window, its share left and its reset", () => {
    const options = usageOptions(reports, now)
    expect(options.map((option) => option.title)).toEqual([
      "5 hours: 62% left, resets in 1h 30m",
      "week (fake-large): 80% left, reset time unknown",
      "No quota numbers reported",
    ])
  })

  test("values keep the agent, window name and model apart", () => {
    const values = usageOptions(reports, now).map((option) => option.value)
    expect(values).toEqual(["claude:5 hours:", "claude:week:fake-large", "codex"])
  })

  test("the category and the source line name the agent", () => {
    const [first, , empty] = usageOptions(reports, now)
    expect(first?.category).toBe("Claude Code")
    expect(first?.description).toBe("Claude Code: from fake usage file")
    expect(empty?.description).toBe("Codex: from fake cache Numbers are a day old.")
  })

  test("no reports gives no options", () => {
    expect(usageOptions([], now)).toEqual([])
  })
})

describe("usageOptions with errors and job costs", () => {
  test("a failed last read is a row of its own, after the windows that stay", () => {
    const failed: UsageReport[] = [{ ...reports[0]!, error: "The usage file could not be read." }]
    const options = usageOptions(failed, now)
    expect(options.map((option) => option.title)).toEqual([
      "5 hours: 62% left, resets in 1h 30m",
      "week (fake-large): 80% left, reset time unknown",
      "Last read failed: The usage file could not be read.",
    ])
    expect(options[2]?.value).toBe("error:claude")
  })

  test("an agent whose usage was never read shows only the reason", () => {
    const missing: UsageReport[] = [
      { agent: "codex", fetched: now, source: "none", note: "not read: codex is not installed", windows: [] },
    ]
    expect(usageOptions(missing, now)).toEqual([{ title: "Codex is not installed", value: "codex", category: "Codex" }])
  })

  test("job costs are rows of their own: per agent and model, with the share of a window when measured", () => {
    const options = usageOptions([], now, [
      { agent: "claude", model: "fake-large", jobs: 3, tokens_avg: 1234.4, percent_avg: 2.345, window: "5 hours" },
      { agent: "codex", model: null, jobs: 1, tokens_avg: 90, percent_avg: null, window: null },
    ])
    expect(options.map((option) => option.title)).toEqual([
      "Claude Code fake-large: 3 jobs, 1,234 tokens each",
      "Codex default model: 1 job, 90 tokens each",
    ])
    expect(options.map((option) => option.description)).toEqual(["2.3% of 5 hours per job", "share not measured"])
    expect(options[0]?.category).toBe("Job cost")
    expect(options[0]?.value).toBe("cost:claude:fake-large")
  })
})
