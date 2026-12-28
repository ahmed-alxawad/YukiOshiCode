import { describe, expect, it } from "bun:test"
import {
  findJob,
  getRunLogs,
  loadJobs,
  saveJobs,
  withJobsLock,
  writeRunLog,
  type ScheduleJob,
} from "../../src/schedule/store"

const job = (id: string, enabled = true): ScheduleJob => ({
  id,
  name: `job ${id}`,
  cron: "0 9 * * *",
  prompt: "summarize the changes",
  directory: process.cwd(),
  auto: false,
  enabled,
  createdAt: Date.now(),
})

// Adds one job under the jobs lock, as `schedule add` does.
const add = (item: ScheduleJob) =>
  withJobsLock(async () => {
    const jobs = await loadJobs()
    await saveJobs([...jobs.filter((existing) => existing.id !== item.id), item])
  })

const cleanup = (ids: string[]) =>
  withJobsLock(async () => {
    const jobs = await loadJobs()
    await saveJobs(jobs.filter((existing) => !ids.includes(existing.id)))
  })

describe("scheduled job lifecycle", () => {
  it("lists the run logs newest first and reads the latest one", async () => {
    const jobId = `logs-${Date.now()}`
    await writeRunLog(jobId, "first run", 1_000_000)
    await writeRunLog(jobId, "second run", 2_000_000)
    const entries = await getRunLogs(jobId)
    expect(entries.length).toBe(2)
    expect(await Bun.file(entries[0]!.path).text()).toBe("second run")
    expect(await Bun.file(entries[1]!.path).text()).toBe("first run")
  })

  it("turns a job off and on again, and keeps the other jobs", async () => {
    const id = `toggle-${Date.now()}`
    const other = `keep-${Date.now()}`
    await add(job(id))
    await add(job(other))
    try {
      await withJobsLock(async () => {
        const jobs = await loadJobs()
        await saveJobs(jobs.map((item) => (item.id === id ? { ...item, enabled: false } : item)))
      })
      expect((await findJob(id))?.enabled).toBe(false)
      expect((await findJob(other))?.enabled).toBe(true)

      await withJobsLock(async () => {
        const jobs = await loadJobs()
        await saveJobs(jobs.map((item) => (item.id === id ? { ...item, enabled: true } : item)))
      })
      expect((await findJob(id))?.enabled).toBe(true)
    } finally {
      await cleanup([id, other])
    }
  })

  it("keeps both jobs when two adds run at the same time", async () => {
    const first = `race-a-${Date.now()}`
    const second = `race-b-${Date.now()}`
    try {
      await Promise.all([add(job(first, false)), add(job(second, false))])
      const ids = (await loadJobs()).map((item) => item.id)
      expect(ids).toContain(first)
      expect(ids).toContain(second)
    } finally {
      await cleanup([first, second])
    }
  })
})
