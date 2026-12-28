import type { AgentsClient, JobInfo, JobResult } from "@yukioshi/agents"
import { lastSeq } from "./list.js"
import { BackgroundAgentsEvent } from "@yukioshi/schema/background-agents-event"
import { Effect } from "effect"
import * as Actions from "./actions.js"

// Job changes travel on the server's one event stream (EventFeed) as the ephemeral bus event defined in the schema.
export const JobChanged = BackgroundAgentsEvent.Job

export interface Follow {
  readonly open: (signal?: AbortSignal) => Promise<AgentsClient>
  /** Whether a job belongs to the folder of this location: only its changes are published. */
  readonly inFolder: (info: JobInfo) => boolean
  readonly publish: (
    kind: "job.state" | "job.finished" | "job.notice",
    info: JobInfo,
    result?: JobResult,
    notice?: { readonly level: string; readonly text: string },
  ) => Effect.Effect<void>
}

/** Whether a job state ends the job: nothing more will happen to it without a new start or resume. */
export function isFinal(state: string) {
  return state === "done" || state === "failed" || state === "stopped"
}

/**
 * One connection to the backend's events, for all jobs, from the newest event on: each change of a job of the folder
 * is published, and a finished job also its result. Ends when the backend closes the connection or the signal aborts;
 * the caller decides about a new attempt. Jobs started outside the server (by the TUI or the cli) are followed too.
 */
export function followBackend(follow: Follow, signal: AbortSignal): Effect.Effect<void> {
  // A rejected promise is a failure here (tryPromise), so the caller can ask again; Effect.promise would end the fiber.
  return Effect.tryPromise(async () => {
    const client = await follow.open(signal)
    try {
      const after = await lastSeq(client, signal)
      // The backend may have started only now, or been away: a job that already works sends no further state event,
      // so it is told once here. A working job raises no notice, so nothing is shown twice.
      for (const info of await Actions.jobs(client, (job) => job.state === "working" && follow.inFolder(job))) {
        if (signal.aborted) return
        if (info.state === "working") await Effect.runPromise(follow.publish("job.state", info))
      }
      for await (const event of client.events({ after, signal })) {
        if (signal.aborted) return
        // A state change, a question that arrives or is closed: each one changes what the user sees of the job.
        if (event.type !== "state" && event.type !== "request" && event.type !== "request_closed" && event.type !== "notice") continue
        // The state of a state event is the state it reports, even when the job has moved on since.
        const current = await Actions.status(client, event.job)
        const info = event.type === "state" ? { ...current, state: event.state } : current
        if (signal.aborted) return
        if (!follow.inFolder(info)) continue
        // A notice of the backend is passed on as it is; the text is made plain where it is shown.
        if (event.type === "notice") {
          await Effect.runPromise(follow.publish("job.notice", info, undefined, { level: event.level, text: event.text }))
          continue
        }
        await Effect.runPromise(follow.publish("job.state", info))
        if (event.type === "state" && isFinal(event.state)) {
          // The result is optional: a job that ended without one is still reported as finished.
          const result = await Actions.result(client, event.job).catch(() => undefined)
          if (signal.aborted) return
          await Effect.runPromise(follow.publish("job.finished", info, result as JobResult | undefined))
        }
      }
    } finally {
      await client.close()
    }
  }).pipe(
    Effect.catch((error) =>
      signal.aborted ? Effect.void : Effect.logDebug("background agents: the job events are not followed", { error }),
    ),
  )
}
