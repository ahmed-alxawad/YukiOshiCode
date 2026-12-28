import { describe, expect, test } from "bun:test"
import { journeyLines, retiredNames } from "../src/skill/journey"

describe("yukioshi skill journey", () => {
  test("orders learned, updated and used events by day", () => {
    const day = (text: string) => Date.parse(`${text}T12:00:00Z`)
    const lines = journeyLines(
      {
        alpha: { created: day("2026-12-01"), updated: day("2026-12-03"), uses: 2, lastUsed: day("2026-12-10") },
        beta: { created: day("2026-12-05"), updated: day("2026-12-05"), uses: 0 },
      },
      ["gamma"],
    )
    expect(lines).toEqual([
      "2026-12-01  learned  alpha",
      "2026-12-03  updated  alpha",
      "2026-12-05  learned  beta",
      "2026-12-10  last used  alpha (2 use(s) in all)",
      "Retired (kept in .archive, not deleted): gamma",
      "2 learned skill(s) active.",
    ])
  })

  test("says so when nothing was learned, and strips the timestamp from archive names", () => {
    expect(journeyLines({}, [])).toEqual(["No learned skills yet.", "0 learned skill(s) active."])
    expect(retiredNames(["alpha-1767225600000", "beta"])).toEqual(["alpha", "beta"])
  })
})
