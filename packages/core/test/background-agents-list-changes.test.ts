import { describe, expect, test } from "bun:test"
import { AgentsError, type JobInfo, type JobState } from "@yukioshi/agents"
import { listJobs } from "@yukioshi/core/background-agents/list"

// A backend whose jobs change between its pages. `between` runs before each answer, with the call number and the
// request, and may change the jobs; returning "fail" makes that page fail.
type Params = { all?: boolean; limit?: number; after?: string; order?: "oldest" | "newest"; state?: JobState[] }

const job = (n: number, state: JobState): JobInfo =>
  ({ id: `job-${n}`, agent: "claude", state, requests: [], last_seq: n, created: n }) as unknown as JobInfo

// Jobs 0..259, oldest first: every 100th is running, the others are done.
const seed = () => Array.from({ length: 260 }, (_, n) => job(n, n % 100 === 0 ? "working" : "done"))

function changing(jobs: JobInfo[], between: (call: number, params: Params, jobs: JobInfo[]) => "fail" | void) {
  let calls = 0
  const client = {
    call: async (_: string, params: Params) => {
      calls += 1
      if (between(calls, params, jobs) === "fail") throw new Error("the page failed")
      let rows = params.all ? jobs : jobs.filter((row) => row.state !== "done")
      if (params.state !== undefined) rows = rows.filter((row) => params.state!.includes(row.state))
      if (params.order === "newest") rows = [...rows].reverse()
      if (params.after !== undefined) {
        const at = rows.findIndex((row) => row.id === params.after)
        // The backend refuses an `after` id it no longer has on record.
        if (at < 0) throw new AgentsError("protocol" as never, "unknown after", { rpcCode: -32602 })
        rows = rows.slice(at + 1)
      }
      // A copy, as the backend sends it over the wire: a later change to the store does not change a page read before.
      return rows.slice(0, params.limit ?? rows.length).map((row) => ({ ...row }))
    },
  }
  return { client: client as never, calls: () => calls }
}

const ids = (jobs: JobInfo[]) => jobs.map((row) => row.id)
const unfinishedIn = (jobs: JobInfo[]) => jobs.filter((row) => row.state !== "done").map((row) => row.id)

describe("the job list while jobs change between pages", () => {
  test("a job that finishes between the reads is listed once", async () => {
    const jobs = seed()
    const { client } = changing(jobs, (call, _params, store) => {
      // job-100 is running at the start; it finishes before the finished pages are read.
      if (call === 2) store.find((row) => row.id === "job-100")!.state = "done"
    })
    const found = await listJobs(client)
    expect(ids(found.jobs).filter((id) => id === "job-100").length).toBe(1)
  })

  test("a job that restarts between the reads (finished to running) is listed once, as unfinished", async () => {
    const jobs = seed()
    const { client } = changing(jobs, (call, _params, store) => {
      // job-5 was done when the finished pages were read; it runs again before the last unfinished read.
      if (call === 3) store.find((row) => row.id === "job-5")!.state = "working"
    })
    const found = await listJobs(client)
    expect(ids(found.jobs).filter((id) => id === "job-5").length).toBe(1)
    expect(found.jobs.find((row) => row.id === "job-5")!.state).toBe("working")
  })

  test("a running job is never missing, even when a page of the finished jobs changes the store", async () => {
    const jobs = seed()
    const { client } = changing(jobs, (call, _params, store) => {
      // Between the pages, a running job finishes and a finished one restarts; the running ones stay.
      if (call === 2) store.find((row) => row.id === "job-100")!.state = "done"
      if (call === 3) store.find((row) => row.id === "job-150")!.state = "working"
    })
    const found = await listJobs(client, { finished: 150 })
    const present = new Set(ids(found.jobs))
    for (const id of unfinishedIn(seed().map((row) => (row.id === "job-100" ? { ...row, state: "done" } : row)))) {
      if (id === "job-100") continue
      expect(present.has(id)).toBe(true)
    }
    expect(present.has("job-150")).toBe(true)
  })

  test("the removal of the `after` job restarts the finished read and the list does not fail", async () => {
    const jobs = seed()
    let removed = false
    const { client, calls } = changing(jobs, (_call, params, store) => {
      // The second finished page asks after the job it was sent; that job is removed once, before the answer.
      if (!removed && params.after !== undefined && params.order === "newest") {
        removed = true
        const at = store.findIndex((row) => row.id === params.after)
        if (at >= 0) store.splice(at, 1)
      }
    })
    const found = await listJobs(client, { finished: 150 })
    expect(new Set(ids(found.jobs)).size).toBe(found.jobs.length)
    expect(calls()).toBeGreaterThan(3)
    for (const id of unfinishedIn(seed())) expect(ids(found.jobs)).toContain(id)
    expect(found.jobs.filter((row) => row.state === "done").length).toBe(150)
  })

  test("a failed page fails the list, so the caller keeps the list it showed", async () => {
    const jobs = seed()
    const { client } = changing(jobs, (call) => (call === 2 ? "fail" : undefined))
    await expect(listJobs(client)).rejects.toThrow("the page failed")
  })
})
