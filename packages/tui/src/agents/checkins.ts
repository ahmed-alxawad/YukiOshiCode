import type { JobInfo } from "@yukioshi/agents/types"
import { agentName } from "./format"

/** The `agent_checkins` setting: off unless the user turns it on. */
export type CheckInSetting = { enabled?: boolean; every_minutes?: number } | undefined

const DEFAULT_MINUTES = 10

/** Minutes between notes, or undefined when they are off. */
export function checkInMinutes(setting: CheckInSetting): number | undefined {
  if (setting?.enabled !== true) return undefined
  return setting.every_minutes ?? DEFAULT_MINUTES
}

export type CheckInNotice = { variant: "info"; title: string; message: string }

/**
 * Notes that a job has worked another interval. It reads only the job events the TUI already gets and the clock the
 * caller gives it. It starts nothing, sends nothing, and never reaches the model: the notes are shown on screen only.
 */
export function createCheckIns(minutes: number, notify: (notice: CheckInNotice) => void) {
  const every = minutes * 60_000
  // The first time a job is seen working is its start; `noted` is the last interval already shown for it.
  const working = new Map<string, { label: string; since: number; noted: number }>()
  return {
    observe(job: JobInfo, now: number) {
      if (job.state !== "working") {
        working.delete(job.id)
        return
      }
      if (!working.has(job.id)) working.set(job.id, { label: `${agentName(job.agent)} job ${job.id}`, since: now, noted: 0 })
    },
    tick(now: number) {
      for (const entry of working.values()) {
        // One note per tick at most, even after a long pause: the note says the time worked so far.
        const due = Math.floor((now - entry.since) / every)
        if (due <= entry.noted) continue
        entry.noted = due
        notify({
          variant: "info",
          title: "Still working",
          message: `${entry.label} has worked for ${due * minutes} min. This note is on screen only: nothing was sent to the agent or the model.`,
        })
      }
    },
  }
}
