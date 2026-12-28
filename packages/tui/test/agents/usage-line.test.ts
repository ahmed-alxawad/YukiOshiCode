import { describe, expect, test } from "bun:test"
import type { UsageWindow } from "@yukioshi/agents/types"
import { usageLines } from "../../src/agents/usage-line"

const now = Date.UTC(2026, 11, 27, 12, 0)
const five: UsageWindow = { name: "5 hours", percent_left: 62.4, resets_at: now + 60 * 60_000, minutes: 300, model: null }
const week: UsageWindow = { name: "week", percent_left: 41, resets_at: null, minutes: 10080, model: null }
const modelWeek: UsageWindow = { name: "week", percent_left: 3, resets_at: null, minutes: 10080, model: "fake-large" }

describe("usageLines", () => {
  test("both the 5 hour and the week window, rounded, with no age when the value is fresh", () => {
    const lines = usageLines([{ name: "Claude Code", windows: [five, week], fetched: now - 60_000 }], now)
    expect(lines).toEqual([{ label: "Claude Code", text: "Claude Code 5h 62% · week 41%" }])
  })

  test("a value older than two minutes shows its age; exactly two minutes does not", () => {
    const old = usageLines([{ name: "Claude Code", windows: [five, week], fetched: now - 5 * 60_000 }], now)
    expect(old[0]?.text).toBe("Claude Code 5h 62% · week 41% (5 min ago)")
    const edge = usageLines([{ name: "Claude Code", windows: [five, week], fetched: now - 2 * 60_000 }], now)
    expect(edge[0]?.text).toBe("Claude Code 5h 62% · week 41%")
  })

  test("a window that is missing is unknown, never a guessed value", () => {
    const lines = usageLines([{ name: "Codex", windows: [week], fetched: now }], now)
    expect(lines[0]?.text).toBe("Codex 5h unknown · week 41%")
  })

  test("no window at all, or no reading, is unknown", () => {
    expect(usageLines([{ name: "Antigravity", windows: [], fetched: undefined }], now)[0]?.text).toBe("Antigravity unknown")
    expect(usageLines([{ name: "OpenCode", windows: [modelWeek], fetched: now }], now)[0]?.text).toBe("OpenCode unknown")
  })

  test("per model windows are left out of the sidebar line", () => {
    const lines = usageLines([{ name: "Claude Code", windows: [five, modelWeek, week], fetched: now }], now)
    expect(lines[0]?.text).toBe("Claude Code 5h 62% · week 41%")
  })

  test("entries sharing one limit are one line, read from the newest value", () => {
    const lines = usageLines(
      [
        { name: "Codex", windows: [five], fetched: now - 10 * 60_000, shared: "ChatGPT" },
        { name: "YukiOshi", windows: [five, week], fetched: now - 60_000, shared: "ChatGPT" },
        { name: "Claude Code", windows: [week], fetched: now },
      ],
      now,
    )
    expect(lines).toEqual([
      { label: "ChatGPT (Codex, YukiOshi)", text: "ChatGPT (Codex, YukiOshi) 5h 62% · week 41%" },
      { label: "Claude Code", text: "Claude Code 5h unknown · week 41%" },
    ])
  })

  test("names are shown as plain text: control characters are written out, not sent", () => {
    const lines = usageLines([{ name: "Claude\u001b[2J Code", windows: [], fetched: undefined }], now)
    expect(lines[0]?.label).toBe("Claude\\x1b[2J Code")
  })
})
