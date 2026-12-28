import { describe, expect, test } from "bun:test"
import { parseRounds } from "@yukioshi/core/plugin/goal"

describe("/goal --max-rounds", () => {
  test("a plain objective keeps the default limit", () => {
    expect(parseRounds("ship the release")).toEqual({ objective: "ship the release" })
  })

  test("the flag sets the limit for this goal and the rest is the objective", () => {
    expect(parseRounds("--max-rounds 5 fix the login test")).toEqual({
      objective: "fix the login test",
      maxRounds: 5,
    })
  })

  test("the flag must be a whole number above zero", () => {
    for (const text of ["--max-rounds 0 fix it", "--max-rounds -2 fix it", "--max-rounds 2.5 fix it", "--max-rounds x fix it"]) {
      expect(parseRounds(text)).toEqual({ error: expect.stringContaining("Usage: /goal --max-rounds") })
    }
  })

  test("the flag without an objective is an error", () => {
    expect(parseRounds("--max-rounds 3")).toEqual({ error: expect.stringContaining("Usage") })
  })

  test("a word that only starts like the flag is part of the objective", () => {
    expect(parseRounds("--max-roundsabc is broken")).toEqual({ objective: "--max-roundsabc is broken" })
  })
})
