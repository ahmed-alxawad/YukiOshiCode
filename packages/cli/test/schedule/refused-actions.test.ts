import { describe, expect, it } from "bun:test"
import { refusedActions } from "../../src/schedule/runner"

describe("refusals of an unattended scheduled run", () => {
  it("names each action the run refused, with its resources", () => {
    const output = [
      "! permission requested: bash (rm -rf build); auto-rejecting. This non-interactive run cannot ask",
      "some model text",
      "! permission requested: write (src/a.ts, src/b.ts); auto-rejecting",
    ].join("\n")
    expect(refusedActions(output)).toEqual(["bash (rm -rf build)", "write (src/a.ts, src/b.ts)"])
  })

  it("finds nothing in a run that refused nothing", () => {
    expect(refusedActions("Completed successfully\nno permission requests here")).toEqual([])
  })
})
