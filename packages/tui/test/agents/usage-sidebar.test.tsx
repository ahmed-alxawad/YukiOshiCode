/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { testRender } from "@opentui/solid"
import { UnavailableBlock, UsageBlock } from "../../src/feature-plugins/sidebar/usage"
import { OLDER_BACKEND_HINT } from "../../src/agents/usage-monitor"
import type { UsageEntry } from "../../src/agents/usage-line"

const now = Date.now()
const colour = "#ffffff" as never

test("the sidebar block lists one line per entry and says unknown when there is none", async () => {
  const entries: UsageEntry[] = [
    {
      name: "Claude Code",
      windows: [
        { name: "5 hours", percent_left: 62, resets_at: null, minutes: 300, model: null },
        { name: "week", percent_left: 41, resets_at: null, minutes: 10080, model: null },
      ],
      fetched: now - 5 * 60_000,
    },
  ]
  const app = await testRender(() => <UsageBlock entries={entries} base={colour} muted={colour} />, { width: 60, height: 10 })
  try {
    for (let i = 0; i < 20 && !app.captureCharFrame().includes("week 41%"); i++) {
      await Bun.sleep(10)
      await app.renderOnce()
    }
    const frame = app.captureCharFrame()
    expect(frame).toContain("Usage")
    expect(frame).toContain("Claude Code 5h 62% · week 41% (5 min ago)")
  } finally {
    app.renderer.destroy()
  }
})

test("no entries: unknown", async () => {
  const app = await testRender(() => <UsageBlock entries={[]} base={colour} muted={colour} />, { width: 60, height: 6 })
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("unknown")
  } finally {
    app.renderer.destroy()
  }
})

test("an older backend: the block says unavailable with one short hint and no values", async () => {
  const app = await testRender(() => <UnavailableBlock hint={OLDER_BACKEND_HINT} base={colour} muted={colour} />, { width: 60, height: 6 })
  try {
    await app.renderOnce()
    const frame = app.captureCharFrame()
    expect(frame).toContain("Usage")
    expect(frame).toContain("unavailable")
    expect(frame).toContain(OLDER_BACKEND_HINT)
    expect(frame).not.toContain("5h")
  } finally {
    app.renderer.destroy()
  }
})
