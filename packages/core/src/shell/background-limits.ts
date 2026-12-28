export * as BackgroundShellLimits from "./background-limits.js"

// The settings and audit lines of shell commands that run in the background. Background shell is on with the
// background_shell flag or the background_shell config key (read from trusted files only: an untrusted project
// file drops that key). The job tools and these limits follow that switch.

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Entry } from "@yukioshi/schema/config"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { Audit } from "../audit/index.js"
import { Config } from "../config.js"

export const DEFAULT_MAX_JOBS = 4
export const DEFAULT_MAX_MINUTES = 30
export const DEFAULT_RUN_WAIT_SECONDS = 60

export interface Settings {
  readonly enabled: boolean
  readonly maxJobs: number
  /** How long a background command may run without a timeout of its own. */
  readonly maxMs: number
  /** How long a one-off run waits for its background commands before it stops them. */
  readonly runWaitMs: number
}

export function settings(flagOn: boolean, entries: readonly Entry[]): Settings {
  const configured = Config.latest(entries, "background_shell")
  return {
    enabled: flagOn || configured?.enabled === true,
    maxJobs: configured?.max_jobs ?? DEFAULT_MAX_JOBS,
    maxMs: (configured?.max_minutes ?? DEFAULT_MAX_MINUTES) * 60_000,
    runWaitMs: (configured?.run_wait_seconds ?? DEFAULT_RUN_WAIT_SECONDS) * 1000,
  }
}

/** Refuses one more background command while the session already runs `maxJobs` of them. */
export const admit = (running: number, maxJobs: number) =>
  running < maxJobs
    ? Effect.void
    : Effect.fail(
        new ToolFailure({
          message: `This session already runs ${maxJobs} background commands. Stop one with job_stop or wait for one to finish.`,
        }),
      )

/** Background commands of one session that are still running. */
export const runningIn = (
  jobs: ReadonlyArray<{ readonly kind: string; readonly status: string; readonly sessionID: string }>,
  sessionID: string,
) => jobs.filter((job) => job.kind === "shell" && job.status === "running" && job.sessionID === sessionID).length

/** One line in the audit log for a background command: start, stop (by the agent or a cancel) or exit. */
export const audit = (
  event: "start" | "stop" | "exit",
  fields: { readonly id: string; readonly sessionID: string; readonly command: string; readonly cwd?: string },
  extra: Record<string, unknown> = {},
) =>
  Effect.gen(function* () {
    const config = yield* Config.Service
    const global = yield* Global.Service
    if (!Audit.enabled(yield* config.entries(), global.config)) return
    yield* Effect.promise(() =>
      Audit.writeEntry(Audit.root(global.state), {
        event: `background_shell.${event}`,
        session: fields.sessionID,
        job: fields.id,
        command: fields.command.slice(0, 500),
        ...(fields.cwd ? { directory: fields.cwd } : {}),
        ...extra,
      }),
    ).pipe(Effect.ignore)
  })
