import { describe, expect, test } from "bun:test"
import { LearningPlugin } from "../../src/plugin/learning"
import { LearningSettings } from "../../src/learning/settings"

describe("learning nudges", () => {
  test("a turn qualifies when it was long or fixed an error", () => {
    expect(LearningPlugin.qualifies({ calls: 8, failed: false, fixed: false }, 8)).toBe(true)
    expect(LearningPlugin.qualifies({ calls: 7, failed: false, fixed: false }, 8)).toBe(false)
    expect(LearningPlugin.qualifies({ calls: 2, failed: true, fixed: true }, 8)).toBe(true)
    expect(LearningPlugin.qualifies({ calls: 2, failed: true, fixed: false }, 8)).toBe(false)
  })

  test("the reminder says it saves nothing by itself", () => {
    expect(LearningPlugin.REMINDER).toContain("memory_save")
    expect(LearningPlugin.REMINDER).toContain("skill_save")
    expect(LearningPlugin.REMINDER).toContain("permission rules")
  })

  test("nudges are off by default with the thresholds from settings", () => {
    const settings = LearningSettings.nudges([], "/home/user/.config/yukioshi")
    expect(settings).toEqual({ enabled: false, minToolCalls: 8, everyTurns: 20 })
  })
})
