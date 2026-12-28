// The job list, read in pages. A `job.list` without a limit makes the backend read its whole store, so every call of
// the client sends one. Unfinished jobs are asked for by state (all of them, oldest first); finished jobs are asked for
// newest first, so only the pages that hold the wanted ones are read.
//
// Jobs change while the pages are read: one can finish, restart or be removed between two pages. So the unfinished
// jobs are read before and after the finished ones, and the reads are merged by id (the later read wins). A job that
// is unfinished the whole time is in one of the unfinished reads; a job that ended is in the finished read or the
// later unfinished one, once.
import { AgentsError, type AgentsClient, type JobInfo, type JobState } from "@yukioshi/agents"

export const PAGE = 100
/** Finished jobs shown at once; more are asked for by the user. */
export const FINISHED_PAGE = 50

const FINISHED_STATES: JobState[] = ["done", "failed", "stopped"]
const UNFINISHED_STATES: JobState[] = ["queued", "starting", "working", "waiting", "idle", "held"]
const FINISHED: ReadonlySet<JobState> = new Set(FINISHED_STATES)
export const isFinishedJob = (job: Pick<JobInfo, "state">) => FINISHED.has(job.state)

/** JSON-RPC "invalid params": the backend refused a parameter, here an `after` id that is no longer on record. */
const INVALID_PARAMS = -32602
/** Whole reads started again when their `after` id vanished, before the list fails. */
const RESTARTS = 5

type Client = Pick<AgentsClient, "call">

/** The backend's order and state filter, given with a page request. Both are left out to take the default. */
export interface PageQuery {
  order?: "newest"
  state?: JobState[]
}

export async function* jobPages(client: Client, all: boolean, signal?: AbortSignal, size = PAGE, query: PageQuery = {}) {
  let after: string | undefined
  const seen = new Set<string>()
  while (true) {
    const page = await client.call(
      "job.list",
      { all, limit: size, ...(after ? { after } : {}), ...query },
      { signal },
    )
    const fresh = page.filter((job) => !seen.has(job.id))
    // A backend that ignores `after` sends the same jobs again: they are not yielded twice.
    if (page.length > 0 && fresh.length === 0) return
    for (const job of fresh) seen.add(job.id)
    yield fresh
    const last = page.at(-1)?.id
    // A short page is the last. A longer one, or one with jobs seen before, is a backend that does not page.
    if (page.length !== size || last === undefined || fresh.length !== page.length) return
    after = last
  }
}

/**
 * One whole read, from the first page. `take` sees the jobs so far after each page and returns true to end the read.
 * An `after` id that vanished (the job was removed while reading) gives INVALID_PARAMS: the read starts again, so the
 * list does not fail. Other errors are the caller's to show.
 */
async function readPages(
  client: Client,
  query: PageQuery,
  take: (jobs: JobInfo[], page: JobInfo[]) => boolean,
  signal?: AbortSignal,
): Promise<JobInfo[]> {
  for (let restart = 0; ; restart++) {
    const jobs: JobInfo[] = []
    try {
      for await (const page of jobPages(client, true, signal, PAGE, query)) {
        jobs.push(...page)
        if (take(jobs, page)) return jobs
      }
      return jobs
    } catch (error) {
      if (!isVanishedAfter(error) || restart >= RESTARTS) throw error
    }
  }
}

function isVanishedAfter(error: unknown) {
  return error instanceof AgentsError && error.rpcCode === INVALID_PARAMS
}

/** Every job that has not ended: running, waiting, held, queued and idle ones, all of them, oldest first. */
export async function unfinishedJobs(
  client: Client,
  keep: (job: JobInfo) => boolean = () => true,
  signal?: AbortSignal,
): Promise<JobInfo[]> {
  const jobs = await readPages(client, { state: UNFINISHED_STATES }, () => false, signal)
  return jobs.filter((job) => !isFinishedJob(job) && keep(job))
}

/** Every job that has not ended, read in pages. */
export async function activeJobs(client: Client, signal?: AbortSignal): Promise<JobInfo[]> {
  return unfinishedJobs(client, () => true, signal)
}

/**
 * The jobs that have not ended (oldest first), then the newest `finished` ended ones (newest first). `more` is true
 * when older ended jobs may exist; their count is not known without reading the whole store. `keep` narrows the list,
 * for example to one project: the ended jobs it keeps are counted toward the page, so a project still gets its page.
 * A failed page throws; the caller keeps what it showed before.
 */
export async function listJobs(
  client: Client,
  options: { finished?: number; keep?: (job: JobInfo) => boolean; signal?: AbortSignal } = {},
): Promise<{ jobs: JobInfo[]; more: boolean }> {
  const size = options.finished ?? FINISHED_PAGE
  const keep = options.keep ?? (() => true)
  const signal = options.signal
  // Read 1: the unfinished jobs. Read 2: the newest ended ones. Read 3: the unfinished jobs again, for a job that
  // ended in read 2's time window or restarted after it. Later reads win when merged by id.
  const first = await unfinishedJobs(client, keep, signal)
  const ended = await endedNewestFirst(client, size, keep, signal)
  const again = await unfinishedJobs(client, keep, signal)
  const latest = new Map<string, JobInfo>()
  for (const job of [...first, ...ended, ...again]) latest.set(job.id, job)
  const unfinished = [...latest.values()]
    .filter((job) => !isFinishedJob(job))
    // Jobs made at the same time keep the order the backend sent them in.
    .sort((a, b) => a.created - b.created)
  // An ended job that an unfinished read later showed as running is listed with the unfinished ones only, once.
  const finished = ended.filter((job) => isFinishedJob(latest.get(job.id) ?? job)).slice(0, size)
  return { jobs: [...unfinished, ...finished], more: ended.length > size }
}

/**
 * The newest ended jobs, newest first, up to `size + 1` of them (one more tells whether an older page exists). A
 * backend that ignores `order` sends the oldest first: its pages are useless for the newest, so the whole store is
 * read once and sorted here. Such a backend is older; the normal backend never takes that path.
 */
async function endedNewestFirst(
  client: Client,
  size: number,
  keep: (job: JobInfo) => boolean,
  signal?: AbortSignal,
): Promise<JobInfo[]> {
  let oldestFirst = false
  const jobs = await readPages(
    client,
    { order: "newest", state: FINISHED_STATES },
    (read, page) => {
      if (isOldestFirst(page)) {
        oldestFirst = true
        return true
      }
      // The backend filters by state; a job that has not ended is left out here too, whatever the backend sent.
      return read.filter((job) => isFinishedJob(job) && keep(job)).length > size
    },
    signal,
  )
  if (oldestFirst) return allEndedNewestFirst(client, keep, signal)
  return jobs.filter((job) => isFinishedJob(job) && keep(job)).slice(0, size + 1)
}

async function allEndedNewestFirst(client: Client, keep: (job: JobInfo) => boolean, signal?: AbortSignal) {
  const everything = await readPages(client, {}, () => false, signal)
  return everything
    .filter((job) => isFinishedJob(job) && keep(job))
    .sort((a, b) => b.created - a.created || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0))
}

/** A page whose first job is older than its last one: the backend did not sort newest first. */
function isOldestFirst(page: JobInfo[]) {
  const first = page[0]
  const last = page.at(-1)
  return first !== undefined && last !== undefined && first.created < last.created
}

/** The newest event number on record, to follow the events from there. */
export async function lastSeq(client: Client, signal?: AbortSignal): Promise<number> {
  let latest = 0
  for await (const page of jobPages(client, true, signal)) {
    for (const job of page) latest = Math.max(latest, job.last_seq)
  }
  return latest
}
