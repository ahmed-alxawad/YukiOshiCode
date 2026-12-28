import { describe, expect, test } from "bun:test"
import type { JobInfo } from "@yukioshi/agents"
import { activeJobs, lastSeq, listJobs } from "@yukioshi/core/background-agents/list"
import { briefAnswer } from "@yukioshi/core/background-agents/answer"

// 260 jobs, oldest first: every 100th is still running, the others are done.
const JOBS = Array.from({ length: 260 }, (_, i) => ({
  id: `job-${i}`,
  agent: "claude",
  state: i % 100 === 0 ? "working" : "done",
  requests: [],
  last_seq: i,
  created: i,
})) as unknown as JobInfo[]

type Params = { all?: boolean; limit?: number; after?: string; order?: "oldest" | "newest"; state?: string | string[] }

// The backend's paging: all:false is the unfinished jobs, order newest reverses, state filters, after is the last id.
function backend(jobs: JobInfo[] = JOBS) {
  const calls: Params[] = []
  const client = {
    call: async (_: string, params: Params) => {
      calls.push(params)
      let rows = params.all ? jobs : jobs.filter((job) => job.state !== "done")
      if (params.state !== undefined) {
        const states = Array.isArray(params.state) ? params.state : [params.state]
        rows = rows.filter((job) => states.includes(job.state))
      }
      if (params.order === "newest") rows = [...rows].reverse()
      const from = params.after === undefined ? 0 : rows.findIndex((job) => job.id === params.after) + 1
      return rows.slice(from, from + (params.limit ?? rows.length))
    },
  }
  return { calls, client: client as never }
}

const ENDED = ["done", "failed", "stopped"]

describe("the job list in pages", () => {
  test("every unfinished job, then the newest finished ones first; one page is enough for 50", async () => {
    const { calls, client } = backend()
    const found = await listJobs(client)
    expect(found.jobs.slice(0, 3).map((job) => job.id)).toEqual(["job-0", "job-100", "job-200"])
    expect(found.jobs.length).toBe(53)
    expect(found.jobs[3]!.id).toBe("job-259")
    expect(found.jobs.at(-1)!.id).toBe("job-210")
    expect(found.more).toBe(true)
    const finished = calls.filter((call) => call.order === "newest")
    expect(finished.length).toBe(1)
    expect(finished[0]).toMatchObject({ all: true, limit: 100, state: ENDED })
    expect(calls.every((call) => call.limit === 100)).toBe(true)
  })

  test("a page of finished jobs that is not full gives no more; a count past one page reads the next", async () => {
    const { calls, client } = backend()
    const found = await listJobs(client, { finished: 150 })
    expect(found.jobs.length).toBe(153)
    expect(found.more).toBe(true)
    expect(calls.filter((call) => call.order === "newest").length).toBe(2)
    const few = await listJobs(backend(JOBS.slice(0, 5)).client)
    expect(few.more).toBe(false)
    expect(few.jobs.length).toBe(5)
  })

  test("a project filter still gives its full page of finished jobs, reading the pages it needs", async () => {
    const { calls, client } = backend()
    const found = await listJobs(client, { keep: (job) => Number(job.id.slice(4)) % 3 === 0 })
    const ended = found.jobs.filter((job) => job.state === "done")
    expect(ended.length).toBe(50)
    expect(ended[0]!.id).toBe("job-258")
    expect(ended.at(-1)!.id).toBe("job-111")
    expect(found.more).toBe(true)
    expect(calls.filter((call) => call.order === "newest").length).toBe(2)
  })

  test("the unfinished jobs and the newest event number", async () => {
    const { calls, client } = backend()
    expect((await activeJobs(client)).length).toBe(3)
    expect(calls.at(-1)).toMatchObject({ all: true, state: ["queued", "starting", "working", "waiting", "idle", "held"] })
    expect(await lastSeq(client)).toBe(259)
  })

  test("the model gets at most 20 jobs and one line for the rest", () => {
    const lines = briefAnswer("wait", JOBS.slice(0, 25)).split("\n")
    expect(lines.filter((line) => line.startsWith("job-")).length).toBe(20)
    expect(lines.at(-1)).toBe("5 more jobs")
  })
})

describe("the job list against a backend that does not page as asked", () => {
  // A backend that ignores `after` sends the first page again, and one that ignores `order` sends oldest first.
  function oldBackend(options: { ignoreAfter?: boolean; ignoreOrder?: boolean }, jobs: JobInfo[] = JOBS) {
    const client = {
      call: async (_: string, params: Params) => {
        let rows = params.all ? jobs : jobs.filter((job) => job.state !== "done")
        if (params.state !== undefined) {
          const states = Array.isArray(params.state) ? params.state : [params.state]
          rows = rows.filter((job) => states.includes(job.state))
        }
        if (params.order === "newest" && !options.ignoreOrder) rows = [...rows].reverse()
        const from =
          params.after === undefined || options.ignoreAfter ? 0 : rows.findIndex((job) => job.id === params.after) + 1
        return rows.slice(from, from + (params.limit ?? rows.length))
      },
    }
    return client as never
  }

  test("a backend that ignores `after` gives each job once", async () => {
    const found = await listJobs(oldBackend({ ignoreAfter: true }), { finished: 150 })
    const ids = found.jobs.map((job) => job.id)
    expect(new Set(ids).size).toBe(ids.length)
    expect(found.jobs.filter((job) => job.state === "done").length).toBeLessThanOrEqual(150)
  })

  test("a backend that ignores `order` still gives the newest finished jobs", async () => {
    const found = await listJobs(oldBackend({ ignoreOrder: true }))
    const ended = found.jobs.filter((job) => job.state === "done")
    expect(ended.length).toBe(50)
    expect(ended[0]!.id).toBe("job-259")
    expect(ended.at(-1)!.id).toBe("job-210")
  })

  test("a job that ends between the unfinished read and the ended pages is listed once", async () => {
    const jobs = JOBS.map((job) => ({ ...job }))
    const flip = jobs.find((job) => job.id === "job-255")!
    flip.state = "working"
    const inner = oldBackend({}, jobs) as { call: (m: string, p: Params) => Promise<JobInfo[]> }
    const client = {
      call: async (method: string, params: Params) => {
        const rows = await inner.call(method, params)
        const copy = rows.map((job) => ({ ...job }))
        flip.state = "done"
        return copy
      },
    } as never
    const found = await listJobs(client)
    const ids = found.jobs.map((job) => job.id)
    expect(new Set(ids).size).toBe(ids.length)
  })
})
