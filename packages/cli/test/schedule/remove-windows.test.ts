import { describe, expect, test } from "bun:test"
import { jobsAfterRemove } from "../../src/schedule/command"
import type { ScheduleJob } from "@yukioshi/core/schedule/index"

const job = (id: string): ScheduleJob => ({
  id,
  name: id,
  cron: "0 9 * * *",
  prompt: "p",
  directory: "/tmp",
  auto: false,
  enabled: true,
  createdAt: 0,
})

describe("removing a scheduled job", () => {
  test("syncs the removed job as disabled so Windows deletes its task", () => {
    const kept = job("keep01")
    const removed = job("gone01")
    const synced = jobsAfterRemove([kept], removed)
    expect(synced.map((j) => j.id)).toEqual(["keep01", "gone01"])
    expect(synced.find((j) => j.id === "gone01")?.enabled).toBe(false)
    expect(synced.find((j) => j.id === "keep01")?.enabled).toBe(true)
  })
})
