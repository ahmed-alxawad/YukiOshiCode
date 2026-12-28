import { describe, expect, test } from "bun:test"
import { UsageWindows } from "@yukioshi/core/usage-windows"

// Made-up header names, used only by these tests. No real plan header is verified yet (see `UsageWindows.specs`).
const table: UsageWindows.Spec[] = [
  { name: "5 hours", percent_left: "x-test-5h-left", resets_at: "x-test-5h-reset", minutes: "x-test-5h-minutes" },
  { name: "week", percent_left: "x-test-week-left", resets_at: "x-test-week-reset" },
  { name: "week", model: "x-test-model", percent_left: "x-test-model-left", resets_at: "x-test-model-reset" },
]

const now = Date.parse("2026-12-27T12:00:00Z")
const later = now + 60_000
const hour = (hours: number) => new Date(now + hours * 3_600_000).toISOString()

describe("UsageWindows.parse", () => {
  test("missing percent headers are unknown, not zero", () => {
    const read = UsageWindows.parse({ "x-other": "1" }, now, table)
    expect(read).toEqual({ windows: [], error: null, reset_passed: false })
  })

  test("an empty table reads every response as unknown", () => {
    const read = UsageWindows.parse({ "x-test-5h-left": "40" }, now, [])
    expect(read.windows).toEqual([])
    expect(read.error).toBeNull()
  })

  test("reads the 5 hour and week windows with percent, reset and minutes", () => {
    const read = UsageWindows.parse(
      {
        "X-Test-5h-Left": "37.5",
        "x-test-5h-reset": String(Math.floor((now + 2 * 3_600_000) / 1000)),
        "x-test-5h-minutes": "300",
        "x-test-week-left": "80",
        "x-test-week-reset": hour(48),
      },
      now,
      table,
    )
    expect(read.error).toBeNull()
    expect(read.windows).toEqual([
      { name: "5 hours", percent_left: 37.5, resets_at: now + 2 * 3_600_000, minutes: 300, model: null },
      { name: "week", percent_left: 80, resets_at: now + 48 * 3_600_000, minutes: null, model: null },
    ])
  })

  test("a window without a reset header has resets_at null", () => {
    const read = UsageWindows.parse({ "x-test-week-left": "12" }, now, table)
    expect(read.windows).toEqual([{ name: "week", percent_left: 12, resets_at: null, minutes: null, model: null }])
  })

  test("reads a per-model window with its model name", () => {
    const read = UsageWindows.parse(
      { "x-test-model-left": "5", "x-test-model-reset": hour(1), "x-test-model": "model-a" },
      now,
      table,
    )
    expect(read.windows).toEqual([
      { name: "week", percent_left: 5, resets_at: now + 3_600_000, minutes: null, model: "model-a" },
    ])
  })

  test.each([
    ["letters", "abc"],
    ["negative", "-1"],
    ["over 100", "101"],
    ["empty", ""],
    ["two dots", "1.2.3"],
  ])("a malformed percent (%s) is an error and no guessed window", (_label, value) => {
    const read = UsageWindows.parse({ "x-test-5h-left": value }, now, table)
    expect(read.windows).toEqual([])
    expect(read.error).toBe("malformed x-test-5h-left")
  })

  test("a malformed reset time is an error", () => {
    const read = UsageWindows.parse({ "x-test-5h-left": "40", "x-test-5h-reset": "soon" }, now, table)
    expect(read.windows).toEqual([])
    expect(read.error).toBe("malformed x-test-5h-reset")
  })

  test("a malformed minutes value is an error", () => {
    const read = UsageWindows.parse({ "x-test-5h-left": "40", "x-test-5h-minutes": "5h" }, now, table)
    expect(read.error).toBe("malformed x-test-5h-minutes")
  })

  test("reset times in epoch seconds, epoch milliseconds and ISO text all parse to the same instant", () => {
    const target = now + 3_600_000
    for (const value of [String(target / 1000), String(target), new Date(target).toISOString()]) {
      const read = UsageWindows.parse({ "x-test-week-left": "9", "x-test-week-reset": value }, now, table)
      expect(read.windows[0]?.resets_at).toBe(target)
    }
  })

  test("a window whose reset has passed is dropped and asks for a new read", () => {
    const read = UsageWindows.parse(
      { "x-test-5h-left": "40", "x-test-5h-reset": hour(-1), "x-test-week-left": "70" },
      now,
      table,
    )
    expect(read.windows.map((window) => window.name)).toEqual(["week"])
    expect(read.reset_passed).toBe(true)
    expect(read.error).toBeNull()
  })

  test("a reset exactly now has passed", () => {
    const read = UsageWindows.parse({ "x-test-week-left": "70", "x-test-week-reset": hour(0) }, now, table)
    expect(read.windows).toEqual([])
    expect(read.reset_passed).toBe(true)
  })
})

describe("UsageWindows.Store", () => {
  test("keeps the last values with their time and shows the age", () => {
    const store = new UsageWindows.Store()
    store.record("chatgpt", { "x-test-week-left": "70", "x-test-week-reset": hour(100) }, now, table)
    const [snapshot] = store.snapshot(later)
    expect(snapshot?.fetched).toBe(now)
    expect(snapshot?.age_ms).toBe(60_000)
    expect(snapshot?.windows).toEqual([
      { name: "week", percent_left: 70, resets_at: now + 100 * 3_600_000, minutes: null, model: null },
    ])
  })

  test("a failed read keeps the older windows and sets the error", () => {
    const store = new UsageWindows.Store()
    store.record("supergrok", { "x-test-week-left": "70" }, now, table)
    store.record("supergrok", { "x-test-week-left": "nope" }, later, table)
    const [snapshot] = store.snapshot(later)
    expect(snapshot?.error).toBe("malformed x-test-week-left")
    expect(snapshot?.windows.map((window) => window.percent_left)).toEqual([70])
    expect(snapshot?.fetched).toBe(now)
  })

  test("a network failure with no headers keeps the older windows", () => {
    const store = new UsageWindows.Store()
    store.record("zai-coding-plan", { "x-test-week-left": "30" }, now, table)
    store.fail("zai-coding-plan", "timed out", later)
    const [snapshot] = store.snapshot(later)
    expect(snapshot?.error).toBe("timed out")
    expect(snapshot?.windows).toHaveLength(1)
  })

  test("a good read with an unknown format replaces the old windows with unknown", () => {
    const store = new UsageWindows.Store()
    store.record("qwen-coding-plan", { "x-test-week-left": "30" }, now, table)
    store.record("qwen-coding-plan", { "x-other": "1" }, later, table)
    const [snapshot] = store.snapshot(later)
    expect(snapshot?.windows).toEqual([])
    expect(snapshot?.error).toBeNull()
    expect(snapshot?.fetched).toBe(later)
  })

  test("a window drops out of the snapshot once its reset time has passed", () => {
    const store = new UsageWindows.Store()
    store.record("chatgpt", { "x-test-5h-left": "10", "x-test-5h-reset": hour(1), "x-test-week-left": "60" }, now, table)
    const before = store.snapshot(now)[0]
    const after = store.snapshot(now + 2 * 3_600_000)[0]
    expect(before?.windows.map((window) => window.name)).toEqual(["5 hours", "week"])
    expect(after?.windows.map((window) => window.name)).toEqual(["week"])
  })

  test("only ChatGPT is marked as a possible Codex plan, and never as certain", () => {
    const store = new UsageWindows.Store()
    for (const plan of UsageWindows.plans) store.record(plan, { "x-test-week-left": "1" }, now, table)
    for (const snapshot of store.snapshot(now)) {
      if (snapshot.plan === "chatgpt") expect(snapshot.same_plan).toEqual({ agent: "codex", certain: false })
      else expect(snapshot.same_plan).toBeNull()
    }
  })

  test("a plan never read is absent, not reported as zero", () => {
    const store = new UsageWindows.Store()
    expect(store.snapshot(now)).toEqual([])
  })
})
