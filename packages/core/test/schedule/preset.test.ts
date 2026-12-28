import { describe, expect, it } from "bun:test"
import { presetToCron, validateCron } from "../../src/schedule/index"

describe("schedule presets", () => {
  it("turns every, daily and weekly presets into cron expressions", () => {
    expect(presetToCron("every 30m")).toBe("*/30 * * * *")
    expect(presetToCron("every 15 minutes")).toBe("*/15 * * * *")
    expect(presetToCron("every 1h")).toBe("0 * * * *")
    expect(presetToCron("every 6h")).toBe("0 */6 * * *")
    expect(presetToCron("daily 09:00")).toBe("0 9 * * *")
    expect(presetToCron("daily 18:05")).toBe("5 18 * * *")
    expect(presetToCron("weekly mon 09:00")).toBe("0 9 * * 1")
    expect(presetToCron("WEEKLY Sun 23:30")).toBe("30 23 * * 0")
  })

  it("leaves plain cron expressions alone", () => {
    expect(presetToCron("0 9 * * 1-5")).toBeUndefined()
    expect(presetToCron("*/30 * * * *")).toBeUndefined()
  })

  it("produces expressions the cron validator accepts", () => {
    for (const preset of ["every 5m", "daily 00:00", "weekly fri 12:00"]) {
      expect(() => validateCron(presetToCron(preset) ?? "")).not.toThrow()
    }
  })

  it("refuses malformed presets, and the presets that need one-time runs", () => {
    expect(() => presetToCron("every 7m")).toThrow("minutes must divide 60")
    expect(() => presetToCron("every 5h")).toThrow("hours must divide 24")
    expect(() => presetToCron("every soon")).toThrow('write "every 30m"')
    expect(() => presetToCron("daily 25:00")).toThrow("hour must be 0-23")
    expect(() => presetToCron("daily 9am")).toThrow("write it as HH:MM")
    expect(() => presetToCron("weekly funday 09:00")).toThrow("use mon, tue")
    expect(() => presetToCron("after 2h")).toThrow('"after" preset is not available yet')
    expect(() => presetToCron("at 09:00")).toThrow('"at" preset is not available yet')
  })
})
