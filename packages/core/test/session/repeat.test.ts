import { describe, expect, test } from "bun:test"
import { SessionRepeat } from "@yukioshi/core/session/repeat"

describe("/loop parsing", () => {
  test("reads a compound interval", () => {
    expect(SessionRepeat.parseInterval("1h30m")).toBe(5_400_000)
    expect(SessionRepeat.parseInterval("90s")).toBe(90_000)
  })

  test("text that is not an interval is not one", () => {
    expect(SessionRepeat.parseInterval("0m")).toBeUndefined()
    expect(SessionRepeat.parseInterval("fix")).toBeUndefined()
  })

  test("an interval below the minimum is raised and reported", () => {
    expect(SessionRepeat.parse("10s run tests")).toEqual({
      kind: "start",
      intervalMs: 60_000,
      prompt: "run tests",
      clamped: true,
      selfPaced: false,
    })
  })

  test("without an interval the agent paces the loop", () => {
    expect(SessionRepeat.parse("check the deploy")).toMatchObject({ kind: "start", selfPaced: true, prompt: "check the deploy" })
  })

  test("an interval with no prompt is invalid, and stop and status are read", () => {
    expect(SessionRepeat.parse("5m")).toEqual({ kind: "invalid", message: expect.stringContaining("Say what to run") })
    expect(SessionRepeat.parse("stop")).toEqual({ kind: "stop" })
    expect(SessionRepeat.parse("")).toEqual({ kind: "status" })
  })
})

describe("/loop status", () => {
  test("formats durations", () => {
    expect(SessionRepeat.duration(3_723_000)).toBe("1h2m3s")
    expect(SessionRepeat.duration(0)).toBe("0s")
  })

  test("says how to start when nothing runs", () => {
    expect(SessionRepeat.status(undefined, "Stopped.")).toContain("No loop is running")
  })
})

describe("/loop self-paced delays", () => {
  test("a delay the agent picks is kept between the minimum and one hour", () => {
    expect(SessionRepeat.clampWait(5)).toBe(60)
    expect(SessionRepeat.clampWait(600)).toBe(600)
    expect(SessionRepeat.clampWait(90_000)).toBe(3600)
    expect(SessionRepeat.clampWait(5, 10)).toBe(10)
  })
})
