import { describe, expect, test } from "bun:test"
import type { JobInfo } from "@yukioshi/agents/types"
import { checkInMinutes, createCheckIns, type CheckInNotice } from "../../src/agents/checkins"

const MINUTE = 60_000

function job(state: "working" | "done", id = "job-1") {
  return { id, state, agent: "claude" } as JobInfo
}

describe("agent check-in notes", () => {
  test("are off unless the user turns them on", () => {
    expect(checkInMinutes(undefined)).toBeUndefined()
    expect(checkInMinutes({ every_minutes: 5 })).toBeUndefined()
    expect(checkInMinutes({ enabled: true })).toBe(10)
    expect(checkInMinutes({ enabled: true, every_minutes: 3 })).toBe(3)
  })

  test("note a working job once per interval, and only while it works", () => {
    const notes: CheckInNotice[] = []
    const checks = createCheckIns(1, (notice) => notes.push(notice))
    checks.observe(job("working"), 0)
    checks.tick(59_000)
    expect(notes).toHaveLength(0)
    checks.tick(MINUTE + 1000)
    expect(notes.map((notice) => notice.message)).toEqual([
      expect.stringContaining("Claude Code job job-1 has worked for 1 min."),
    ])
    checks.tick(MINUTE + 2000)
    expect(notes).toHaveLength(1)
    checks.observe(job("done"), 2 * MINUTE)
    checks.tick(10 * MINUTE)
    expect(notes).toHaveLength(1)
  })

  test("say on screen only, so nothing reaches the agent or the model", () => {
    const notes: CheckInNotice[] = []
    const checks = createCheckIns(1, (notice) => notes.push(notice))
    checks.observe(job("working"), 0)
    checks.tick(MINUTE)
    expect(notes[0]!.message).toContain("This note is on screen only")
  })
})
