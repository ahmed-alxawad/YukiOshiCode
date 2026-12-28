// Shared parts of the `schedule` commands: job edits under the jobs lock, the system scheduler sync and the
// messages that users see. The commands themselves live in commands/handlers/schedule/.

import { Effect } from "effect"
import { EOL } from "node:os"
import {
  findBlueprint,
  loadJobs,
  saveJobs,
  syncSystemSchedule,
  withJobsLock,
  type ScheduleJob,
} from "@yukioshi/core/schedule/index"
import { randomBytes } from "node:crypto"
import { errorMessage } from "../util/error"

/** Finds a job by exact id or by a unique id prefix of at least six characters. */
export function matchJob(jobs: readonly ScheduleJob[], id: string): ScheduleJob | undefined {
  return jobs.find((j) => j.id === id) ?? (id.length >= 6 ? jobs.find((j) => j.id.startsWith(id)) : undefined)
}

export const notFound = (id: string) =>
  new Error(`Scheduled job not found: ${id}. Run \`yukioshi schedule list\` to see the job IDs.`)

/** Runs `body` with the jobs lock held, so concurrent schedule commands never write back a list missing a change. */
export const withJobs = <A>(body: (jobs: ScheduleJob[]) => Promise<A>) => withJobsLock(async () => body(await loadJobs()))

/** Saves the jobs and brings the system scheduler in line with them. Call inside withJobs. */
export async function commit(jobs: ScheduleJob[]) {
  await saveJobs(jobs)
  await syncSystemSchedule(jobs)
}

/**
 * The list the system scheduler is synced with after a job is removed. The removed job is included as disabled,
 * so that Windows deletes its task; cron and launchd skip disabled jobs.
 */
export function jobsAfterRemove(jobs: readonly ScheduleJob[], removed: ScheduleJob): ScheduleJob[] {
  return [...jobs, { ...removed, enabled: false }]
}

/** Removes a job by id (exact or prefix) and syncs the system scheduler, all under the jobs lock. */
export async function removeJob(id: string) {
  return withJobs(async (jobs) => {
    const job = matchJob(jobs, id)
    if (!job) throw notFound(id)
    jobs.splice(jobs.indexOf(job), 1)
    await saveJobs(jobs)
    await syncSystemSchedule(jobsAfterRemove(jobs, job))
    return job
  })
}

export async function setEnabled(id: string, enabled: boolean) {
  return withJobs(async (jobs) => {
    const job = matchJob(jobs, id)
    if (!job) throw notFound(id)
    job.enabled = enabled
    await commit(jobs)
    return job
  })
}

export function localTime(date: Date) {
  const pad = (n: number) => String(n).padStart(2, "0")
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())} ${zone}`
}

/** Provider keys that exist only as environment variables here; cron does not see them. */
export function envOnlyKeys(env: Record<string, string | undefined> = process.env) {
  return Object.keys(env)
    .filter((name) => /_API_KEY$|^(GITHUB|GH)_TOKEN$/.test(name) && env[name])
    .sort()
}

export function generateId() {
  return randomBytes(4).toString("hex")
}

/**
 * The schedule, prompt and default name that `schedule add` uses: either the typed cron and prompt, or the ones of a
 * ready-made blueprint. A blueprint never adds permissions; the caller keeps the flags the user typed.
 */
export function resolveAddSource(args: { cron?: string; prompt?: string; blueprint?: string }): {
  schedule: string
  prompt: string
  name?: string
} {
  if (args.blueprint !== undefined) {
    if (args.cron !== undefined || args.prompt !== undefined)
      throw new Error(
        "Use either --blueprint <id> or a cron and a prompt, not both. A blueprint brings its own schedule and prompt.",
      )
    const blueprint = findBlueprint(args.blueprint)
    if (!blueprint)
      throw new Error(`No blueprint named "${args.blueprint}". Run \`yukioshi schedule blueprints\` to see the IDs.`)
    return { schedule: blueprint.schedule, prompt: blueprint.prompt, name: blueprint.name }
  }
  if (args.cron === undefined || args.prompt === undefined)
    throw new Error(
      'Give a cron and a prompt, for example `yukioshi schedule add "0 9 * * 1-5" "summarize recent commits"`, or add a ready-made task with `--blueprint <id>` (see `yukioshi schedule blueprints`).',
    )
  return { schedule: args.cron, prompt: args.prompt }
}

/** Prints a message on stdout, one line. */
export function say(message: string) {
  process.stdout.write(message + EOL)
}

/** Turns a failed command into a message on stderr and exit code 1. */
export const report = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  effect.pipe(
    Effect.asVoid,
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  )
