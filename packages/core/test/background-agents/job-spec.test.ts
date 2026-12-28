import { expect, test } from "bun:test"
import { startSpec } from "../../src/background-agents/job"
import type { Settings } from "../../src/background-agents/interface"

test("a started job carries the user's reserve, so the queue keeps it free", () => {
  const settings = { reservePercent: 35, limits: {} } as unknown as Settings
  const spec = startSpec({ action: "start", prompt: "hi" } as never, { cwd: "/work", policy: {}, settings })
  expect(spec.reserve_percent).toBe(35)
})
