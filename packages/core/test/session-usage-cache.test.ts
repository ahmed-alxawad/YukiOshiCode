import { describe, expect, test } from "bun:test"
import { SessionUsage } from "../src/session/usage"

describe("cacheHitRate", () => {
  test("is undefined when nothing was read from the cache", () => {
    expect(SessionUsage.cacheHitRate(0, 100)).toBeUndefined()
    expect(SessionUsage.cacheHitRate(0, 0)).toBeUndefined()
  })

  test("is the cached share of all input as a whole percent", () => {
    expect(SessionUsage.cacheHitRate(75, 25)).toBe(75)
    expect(SessionUsage.cacheHitRate(1, 2)).toBe(33)
  })
})
