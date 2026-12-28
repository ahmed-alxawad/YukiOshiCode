import { describe, expect, test } from "bun:test"
import type { ApiSummary, Bucket } from "@yukioshi/core/api-usage"
import { apiUsageLines } from "../../src/feature-plugins/sidebar/api-line"

const bucket = (overrides: Partial<Bucket> & { rows: number }): Bucket => ({
  input: 0,
  output: 0,
  cacheRead: 0,
  cost: null,
  costSource: "unknown",
  ...overrides,
})
const summary = (today: Bucket, week = bucket({ rows: 0 }), month = bucket({ rows: 0 })): ApiSummary => ({
  today: { ...today, models: [] },
  week: { ...week, models: [] },
  month: { ...month, models: [] },
  skipped: { subscription: 0, unknown: 0 },
})

describe("sidebar API line", () => {
  test("shows a reported cost without a marker and rounds it to cents", () => {
    expect(apiUsageLines(summary(bucket({ rows: 2, cost: 0.8421, costSource: "provider" })))).toEqual(["API today $0.84"])
  })

  test("marks a catalog estimate as an estimate", () => {
    expect(apiUsageLines(summary(bucket({ rows: 1, cost: 0.5, costSource: "estimate" })))).toEqual([
      "API today $0.50 estimate",
    ])
  })

  test("an unknown price reads unknown, never zero", () => {
    expect(apiUsageLines(summary(bucket({ rows: 1, cost: null, costSource: "unknown" })))).toEqual(["API today unknown"])
  })

  test("week and month appear only when they have usage", () => {
    const lines = apiUsageLines(
      summary(
        bucket({ rows: 0, cost: 0 , costSource: "provider" }),
        bucket({ rows: 3, cost: 2.5, costSource: "provider" }),
        bucket({ rows: 0 }),
      ),
    )
    expect(lines).toEqual(["API today $0.00", "API week $2.50"])
  })

  test("no summary yet shows nothing", () => {
    expect(apiUsageLines(undefined)).toEqual([])
  })
})
