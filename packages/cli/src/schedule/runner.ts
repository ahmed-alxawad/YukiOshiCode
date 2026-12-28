// Runs one scheduled job (`yukioshi schedule run <id>`, also started by the OS scheduler).
// The prompt runs as a normal non-interactive run on the server: output is captured into a run log,
// a run that takes too long is stopped, and the job's last result is recorded in jobs.json.

import { Service, type Endpoint } from "@yukioshi/client/effect/service"
import { YukiOshi } from "@yukioshi/client/promise"
import { noTimeoutFetch } from "@yukioshi/util/no-timeout-fetch"
import { existsSync } from "node:fs"
import { EOL } from "node:os"
import {
  acquireJobLock,
  loadJobs,
  saveJobs,
  withJobsLock,
  writeRunLog,
} from "@yukioshi/core/schedule/index"
import { MAX_TIMER_MS } from "@yukioshi/util/timer"
import { parseRunModel } from "../run/run"
import { runNonInteractivePrompt } from "../run/noninteractive"
import { resolveSessionTarget } from "../session-target"
import { errorMessage } from "../util/error"
import { oneLine } from "../support/terminal"
import { matchJob } from "./command"
import { resolveRunAgent } from "../run/agent-check"

export type RunJobStatus =
  | "success"
  | "failed"
  | "skipped: budget"
  | "skipped: already running"
  | "skipped: disabled"

export type RunJobResult = {
  status: RunJobStatus
  sessionID?: string
  logPath?: string
  error?: string
}

/** A scheduled run that has not finished after this long is stopped (default 2 hours, at most about 24 days). */
export function maxRunMs(env: NodeJS.ProcessEnv = process.env) {
  const seconds = Number(env.YUKIOSHI_SCHEDULE_MAX_RUN_SECONDS)
  return Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, MAX_TIMER_MS) : 2 * 60 * 60 * 1000
}

/**
 * Records how a run ended on its job. Reads the store again instead of writing back the list loaded when the run
 * started: a run can last hours, and jobs added, edited or removed meanwhile must not be undone.
 */
export async function recordResult(jobId: string, lastRunAt: number, lastResult: string) {
  await withJobsLock(async () => {
    const jobs = await loadJobs()
    const current = jobs.find((j) => j.id === jobId)
    if (!current) return
    current.lastRunAt = lastRunAt
    current.lastResult = lastResult
    await saveJobs(jobs)
  })
}

function isBudgetExceeded(text: string): boolean {
  return /budget.*reached/i.test(text) || /budget.*exceeded/i.test(text)
}

/**
 * The actions a run refused because nobody could approve them ("permission requested: <action> (<resources>);
 * auto-rejecting" in its output). An unattended run does not wait for an answer: it refuses and names the action.
 */
export function refusedActions(output: string): string[] {
  return [...output.matchAll(/permission requested: (.+?) \((.*?)\); auto-rejecting/g)].map(
    (match) => `${match[1]} (${match[2]})`,
  )
}

/**
 * Runs `fn` while everything written to stdout and stderr is collected, so the run log holds what a user
 * would have seen. Only a scheduled run owns its process stdio, so the swap is safe here.
 */
async function captureOutput<T>(fn: () => Promise<T>, lines: string[]): Promise<T> {
  const stdoutWrite = process.stdout.write
  const stderrWrite = process.stderr.write
  const collect = (chunk: unknown) => {
    lines.push(typeof chunk === "string" ? chunk : Buffer.from(chunk as Uint8Array).toString("utf8"))
    return true
  }
  process.stdout.write = collect as typeof process.stdout.write
  process.stderr.write = collect as typeof process.stderr.write
  try {
    return await fn()
  } finally {
    process.stdout.write = stdoutWrite
    process.stderr.write = stderrWrite
  }
}

/** The permission mode a job's session gets: `--review` or `--auto` of `schedule add`, else it asks. */
export function jobMode(job: { readonly auto?: boolean; readonly review?: boolean }) {
  if (job.review === true) return "review" as const
  return job.auto === true ? ("auto-all" as const) : ("manual" as const)
}

export async function runJob(
  id: string,
  options: { endpoint: Endpoint; standalone?: boolean; signal?: AbortSignal },
): Promise<RunJobResult> {
  const job = matchJob(await loadJobs(), id)
  if (!job) throw new Error(`Scheduled job not found: ${id}`)
  if (!job.enabled) return { status: "skipped: disabled" }

  const lock = await acquireJobLock(job.id)
  if (!lock) {
    const time = Date.now()
    const message = `Job ${job.id} is already running. Skipping.`
    const logPath = await writeRunLog(job.id, `[${new Date(time).toISOString()}] ${message}${EOL}`, time)
    await recordResult(job.id, time, "skipped: already running")
    return { status: "skipped: already running", logPath }
  }

  const runTime = Date.now()
  const lines: string[] = []
  const log = (line: string) => lines.push(line + EOL)
  const stamp = () => `[${new Date().toISOString()}]`
  const finish = async (statusText: string) => {
    const logPath = await writeRunLog(job.id, lines.join(""), runTime)
    await recordResult(job.id, runTime, statusText)
    return logPath
  }

  try {
    log(`${stamp()} Starting scheduled job "${job.name}" (${job.id})`)
    log(`Directory: ${job.directory}`)
    log(`Prompt: ${job.prompt}`)

    if (!existsSync(job.directory)) {
      const error = `Directory not found: ${job.directory}`
      log(`[ERROR] ${error}`)
      const logPath = await finish(`failed: ${error}`)
      return { status: "failed", logPath, error }
    }

    const limit = maxRunMs()
    const controller = new AbortController()
    let timedOut = false
    let interrupted = false
    const onOuterAbort = () => {
      interrupted = true
      controller.abort()
    }
    if (options.signal?.aborted) onOuterAbort()
    options.signal?.addEventListener("abort", onOuterAbort, { once: true })
    const timer = setTimeout(() => {
      timedOut = true
      log(`${stamp()} Stopping the run: it exceeded the ${Math.round(limit / 1000)}s limit (change it with YUKIOSHI_SCHEDULE_MAX_RUN_SECONDS)`)
      controller.abort()
    }, limit)

    const client = YukiOshi.make({
      baseUrl: options.endpoint.url,
      headers: Service.headers(options.endpoint),
      // Bun's default five-minute deadline ends the event stream of a long run.
      fetch: noTimeoutFetch,
    })

    let sessionID: string | undefined
    let exitCodeBefore: typeof process.exitCode
    try {
      const explicit = parseRunModel(job.model)
      const target = await resolveSessionTarget({
        client,
        location: { directory: job.directory },
        model: explicit
          ? { providerID: explicit.model.providerID, id: explicit.model.modelID, variant: explicit.variant }
          : undefined,
        agent: job.agent === undefined ? undefined : await resolveRunAgent(client, job.directory, job.agent),
        prepare: async (next) => ({ model: next.model, agent: next.agent }),
        signal: controller.signal,
      })
      sessionID = target.session.id
      await client.session.update({ sessionID, title: `Scheduled: ${job.name}` }).catch(() => undefined)
      log(`Session created: ${sessionID}`)

      // Non-interactive runs report failure only through the exit code, so read it back after the run.
      exitCodeBefore = process.exitCode
      process.exitCode = undefined
      await captureOutput(
        () =>
          runNonInteractivePrompt({
            client,
            sessionID: target.session.id,
            location: target.location,
            message: job.prompt,
            files: [],
            agent: target.agent,
            model: target.model,
            thinking: false,
            format: "default",
            // Scheduled runs are unattended: asks are approved only for jobs created with --auto. Asks that
            // the run cannot approve are rejected, never left waiting.
            auto: job.auto === true && job.review !== true,
            mode: jobMode(job),
            standalone: options.standalone ?? false,
            signal: controller.signal,
            renderTool: async () => undefined,
            renderToolError: async () => undefined,
          }),
        lines,
      )
      const failed = process.exitCode === 1
      const output = lines.join("")
      const refused = refusedActions(output)
      let status: RunJobStatus = "success"
      let statusText = "success"
      if (timedOut) {
        status = "failed"
        statusText = `failed: timed out after ${Math.round(limit / 1000)}s (the limit is set by YUKIOSHI_SCHEDULE_MAX_RUN_SECONDS)`
      } else if (interrupted) {
        status = "failed"
        statusText = "failed: interrupted (the process was told to stop)"
      } else if (refused.length > 0) {
        // The run went on without the refused action, but its result is not what the job asked for: fail and name it.
        status = "failed"
        statusText = oneLine(`failed: refused ${refused.join("; ")}`)
      } else if (failed && isBudgetExceeded(output)) {
        status = "skipped: budget"
        statusText = "skipped: budget"
      } else if (failed) {
        status = "failed"
        statusText = "failed: error"
      }
      log(`${stamp()} ${statusText === "success" ? "Completed successfully" : statusText}`)
      const logPath = await finish(statusText)
      return {
        status,
        sessionID,
        logPath,
        ...(status === "failed" ? { error: statusText.replace(/^failed: /, "") } : {}),
      }
    } finally {
      process.exitCode = exitCodeBefore
      clearTimeout(timer)
      options.signal?.removeEventListener("abort", onOuterAbort)
    }
  } catch (cause) {
    const error = errorMessage(cause)
    log(`${stamp()} Execution failed: ${error}`)
    const logPath = await finish(`failed: ${error}`)
    return { status: "failed", logPath, error }
  } finally {
    await lock.release()
  }
}
