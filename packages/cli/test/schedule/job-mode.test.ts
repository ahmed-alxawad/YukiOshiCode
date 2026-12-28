import { describe, expect, it } from "bun:test"
import { jobMode } from "../../src/schedule/runner"

describe("permission mode of a scheduled job", () => {
  it("follows the flags of `schedule add`, and review wins over auto", () => {
    expect(jobMode({})).toBe("manual")
    expect(jobMode({ auto: true })).toBe("auto-all")
    expect(jobMode({ review: true })).toBe("review")
    expect(jobMode({ auto: true, review: true })).toBe("review")
  })
})
