import { describe, expect, test } from "bun:test"
import type { UsageNotice, UsageReport, UsageSnapshot, UsageUpdate } from "@yukioshi/agents/types"
import { createUsageStore, noticeKey, startUsageMonitor, usageEntries, usageNoticeText, watchUsageFeed } from "../../src/agents/usage-monitor"
import type { AgentNotice } from "../../src/agents/notices"

const now = Date.UTC(2026, 11, 27, 12, 0)
const report: UsageReport = {
  agent: "claude",
  fetched: now,
  source: "fake",
  note: null,
  windows: [{ name: "5 hours", percent_left: 62, resets_at: null, minutes: 300, model: null }],
}
const snapshot: UsageSnapshot = { reports: [report], costs: [] }
const notice = (level: UsageNotice["level"], resets_at: number | null = now + 3_600_000): UsageNotice => ({
  agent: "claude",
  window: "5 hours",
  level,
  percent_left: 5,
  resets_at,
})

/** A fake client whose watch yields the given updates, then waits for the signal like the real stream does. */
function fakeWatchClient(updates: UsageUpdate[]) {
  const watches: AbortSignal[] = []
  return {
    watches,
    client: {
      watchUsage(options?: { signal?: AbortSignal }) {
        if (options?.signal) watches.push(options.signal)
        async function* stream() {
          for (const update of updates) yield update
          await new Promise<void>((resolve) => options?.signal?.addEventListener("abort", () => resolve()))
        }
        return stream()
      },
    },
  }
}

describe("watchUsageFeed", () => {
  test("snapshots go to the handler; a notice of the same window, period and level comes once", async () => {
    const changed: UsageSnapshot[] = []
    const notices: UsageNotice[] = []
    const controller = new AbortController()
    const { client } = fakeWatchClient([
      { type: "changed", ...snapshot },
      { type: "notice", ...notice("20") },
      { type: "notice", ...notice("20") },
      { type: "notice", ...notice("20", null) },
      { type: "changed", reports: [], costs: [] },
    ])
    const done = watchUsageFeed(client, controller.signal, {
      changed: (value) => changed.push(value),
      notice: (value) => notices.push(value),
    })
    await Bun.sleep(5)
    controller.abort()
    await done
    expect(changed.map((value) => value.reports.length)).toEqual([1, 0])
    expect(notices.map((value) => value.resets_at)).toEqual([now + 3_600_000, null])
  })

  test("aborting the signal ends the watch and nothing more is handled", async () => {
    const seen: string[] = []
    const controller = new AbortController()
    const { client } = fakeWatchClient([])
    const done = watchUsageFeed(client, controller.signal, { changed: () => seen.push("c"), notice: () => seen.push("n") })
    controller.abort()
    await done
    expect(seen).toEqual([])
  })

  test("the notice key is agent, window, reset time and level", () => {
    expect(noticeKey(notice("5"))).toBe(`claude|5 hours|${now + 3_600_000}|5`)
    expect(noticeKey(notice("empty", null))).toBe("claude|5 hours||empty")
  })
})

describe("usageNoticeText", () => {
  test("one toast text per level", () => {
    expect(usageNoticeText(notice("20"), now).title).toBe("Usage at 20%")
    expect(usageNoticeText(notice("5"), now).title).toBe("Usage at 5%")
    expect(usageNoticeText(notice("empty"), now)).toEqual({
      variant: "warning",
      title: "Usage used up",
      message: "Claude Code 5 hours is used up; resets in 1h 0m.",
    })
    expect(usageNoticeText(notice("back"), now)).toEqual({
      variant: "success",
      title: "Usage back",
      message: "Claude Code 5 hours is back: 5% left; resets in 1h 0m.",
    })
  })

  test("an unknown reset time is said so", () => {
    expect(usageNoticeText(notice("20", null), now).message).toBe("Claude Code 5 hours: 5% left; reset time unknown.")
  })
})

describe("startUsageMonitor", () => {
  test("off by the setting: no client is asked for and nothing is watched", async () => {
    let asked = 0
    const store = createUsageStore()
    const stop = startUsageMonitor({
      enabled: false,
      backgroundAgents: async () => true,
      client: async () => {
        asked++
        return fakeWatchClient([]).client
      },
      store,
      notify() {},
    })
    await Bun.sleep(5)
    stop()
    expect(asked).toBe(0)
    expect(store.watching()).toBe(false)
  })

  test("background agents off: nothing is subscribed even when the setting is on", async () => {
    let asked = 0
    const store = createUsageStore()
    const stop = startUsageMonitor({
      enabled: true,
      backgroundAgents: async () => false,
      client: async () => {
        asked++
        return fakeWatchClient([]).client
      },
      store,
      notify() {},
    })
    await Bun.sleep(5)
    stop()
    expect(asked).toBe(0)
  })

  test("on: snapshots fill the store, notices reach the toast once, and stopping ends the watch", async () => {
    const fake = fakeWatchClient([{ type: "changed", ...snapshot }, { type: "notice", ...notice("5") }, { type: "notice", ...notice("5") }])
    const store = createUsageStore()
    const toasts: AgentNotice[] = []
    const stop = startUsageMonitor({
      enabled: true,
      backgroundAgents: async () => true,
      client: async () => fake.client,
      store,
      notify: (value) => toasts.push(value),
      now: () => now,
    })
    await Bun.sleep(10)
    expect(store.watching()).toBe(true)
    expect(store.reports()).toEqual([report])
    expect(toasts.map((value) => value.title)).toEqual(["Usage at 5%"])
    expect(fake.watches[0]?.aborted).toBe(false)
    stop()
    expect(fake.watches[0]?.aborted).toBe(true)
    await Bun.sleep(5)
    expect(store.watching()).toBe(false)
  })

  test("a watch that fails shows one error toast", async () => {
    const toasts: AgentNotice[] = []
    const store = createUsageStore()
    startUsageMonitor({
      enabled: true,
      backgroundAgents: async () => true,
      client: async () => {
        throw new Error("fake backend is down")
      },
      store,
      notify: (value) => toasts.push(value),
    })
    await Bun.sleep(5)
    expect(toasts).toEqual([{ variant: "error", title: "Usage monitor stopped", message: "fake backend is down" }])
  })
})

describe("usageEntries", () => {
  test("one sidebar entry per agent, named as the agent is", () => {
    expect(usageEntries([report])).toEqual([{ name: "Claude Code", windows: report.windows, fetched: now }])
  })
})
