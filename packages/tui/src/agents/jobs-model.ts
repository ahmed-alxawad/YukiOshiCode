import { plain } from "@yukioshi/core/background-agents/format"
import type { Answer, JobInfo, JobState, Request } from "@yukioshi/agents/types"
import { agentName, formatResetIn, jobStateLabel } from "./format"
import { stringWidth } from "../util/string-width"

export type JobAction = "read" | "send" | "answer" | "rename" | "stop" | "open"

export type JobActionChoice = { action: JobAction; title: string }

export type AnswerChoice = { title: string; answer: Answer | "text" }

const FINISHED: ReadonlySet<JobState> = new Set(["done", "failed", "stopped"])

export function isFinished(state: JobState) {
  return FINISHED.has(state)
}

/** The actions for a job, in the order the dialog shows them. */
export function jobActions(job: Pick<JobInfo, "state">): JobActionChoice[] {
  const actions: JobActionChoice[] = [{ action: "read", title: "Read the result" }]
  if (!isFinished(job.state)) actions.push({ action: "send", title: "Send a message" })
  if (job.state === "waiting") actions.push({ action: "answer", title: "Answer the request" })
  // The title is a label only: a finished job can be renamed too.
  actions.push({ action: "rename", title: "Rename the job" })
  if (!isFinished(job.state)) actions.push({ action: "stop", title: "Stop the job" })
  actions.push({ action: "open", title: "Open in its own terminal" })
  return actions
}

/** A message to a running turn is steered into it; otherwise it becomes the next turn. */
export function sendModeFor(state: JobState): "steer" | "queue" {
  return state === "working" ? "steer" : "queue"
}

export function answerChoices(request: Request): AnswerChoice[] {
  if (request.kind === "permission") {
    return [
      { title: "Allow once", answer: { decision: "allow", scope: "once", option: null, text: null } },
      { title: "Allow for this session", answer: { decision: "allow", scope: "session", option: null, text: null } },
      { title: "Deny", answer: { decision: "deny", scope: "once", option: null, text: null } },
    ]
  }
  const options = request.options.map((option) => ({
    title: plain(option.label),
    answer: { decision: "reply" as const, scope: "once" as const, option: option.id, text: null },
  }))
  return [...options, { title: "Type a reply", answer: "text" }]
}

/**
 * One row per job. The id, state and network level are always on the row; a long title is cut to the room left
 * (`rowWidth` is the width of the list's text), so the row never runs past the dialog edge.
 */
export function jobOptions(jobs: JobInfo[], now: number, rowWidth = 48) {
  return jobs.map((job) => {
    const reset = job.state === "held" ? `, ${formatResetIn(job.held_until, now)}` : ""
    const network = job.network === undefined ? "" : ` · network ${job.network}`
    // Shown only when the backend reports it: an absent value is not guessed, so a row never claims a protection it lacks.
    const protection = job.isolation === undefined ? "" : ` · protection ${job.isolation}`
    const outer = job.only_outer_sandbox ? " · only YukiOshi's sandbox" : ""
    const description = `${job.id} · ${jobStateLabel(job.state)}${reset}${network}${protection}${outer}`
    return {
      title: job.title ? plain(job.title) : `${agentName(job.agent)} job`,
      titleWidth: Math.max(12, rowWidth - stringWidth(description) - 1),
      value: job,
      description,
      // The list shows the id, so typing the id in its filter must find the job too (the filter reads only title, category and searchText).
      searchText: job.id,
    }
  })
}

/**
 * The ids a stop-all ends: every job that has not ended yet. Jobs that already ended are left out, so a stop-all
 * never reports a job as stopped that was finished before.
 */
export function jobsToStop(jobs: Pick<JobInfo, "id" | "state">[]): string[] {
  return jobs.filter((job) => !isFinished(job.state)).map((job) => job.id)
}

/**
 * The running subagents of a session, at any depth: the sessions under it, not the session itself and not any
 * session outside its tree. A subagent that is not running is left out, so it is never interrupted or counted.
 */
export function subagentsToStop(
  sessions: readonly { id: string; parentID?: string | null; status: string }[],
  sessionID: string,
): string[] {
  const children = new Map<string, (typeof sessions)[number][]>()
  for (const session of sessions) {
    if (!session.parentID) continue
    children.set(session.parentID, [...(children.get(session.parentID) ?? []), session])
  }
  const ids: string[] = []
  const seen = new Set<string>([sessionID])
  const pending = [sessionID]
  for (let id = pending.shift(); id !== undefined; id = pending.shift()) {
    for (const child of children.get(id) ?? []) {
      if (seen.has(child.id)) continue
      seen.add(child.id)
      pending.push(child.id)
      if (child.status === "running") ids.push(child.id)
    }
  }
  return ids
}

/**
 * The confirmation of a stop-all: it says how many jobs and how many subagents will stop, and a part with a zero
 * count is left out.
 */
export function stopAllMessage(count: { jobs: number; subagents: number }): string {
  const parts: string[] = []
  if (count.jobs > 0) parts.push(count.jobs === 1 ? "1 running agent job" : `${count.jobs} running agent jobs`)
  if (count.subagents > 0) {
    parts.push(count.subagents === 1 ? "1 running subagent" : `${count.subagents} running subagents`)
  }
  const work = count.jobs + count.subagents === 1 ? "Its work so far stays." : "Their work so far stays."
  return `${parts.join(" and ")} will stop. ${work}`
}

/**
 * Where a `@name` message goes. The name is a job id, or an agent name when exactly one running job has that agent.
 * A job that has ended is named as ended, so the message is not sent and not handed to the model by accident.
 */
export type MentionTarget<T> =
  | { kind: "none" }
  | { kind: "ended"; job: T }
  | { kind: "ambiguous"; count: number }
  | { kind: "job"; job: T }

export function mentionTarget<T extends Pick<JobInfo, "id" | "state" | "agent">>(jobs: T[], name: string): MentionTarget<T> {
  const named = jobs.find((job) => job.id === name)
  if (named) return isFinished(named.state) ? { kind: "ended", job: named } : { kind: "job", job: named }
  const running = jobs.filter((job) => !isFinished(job.state) && job.agent === name)
  if (running.length === 1) return { kind: "job", job: running[0]! }
  if (running.length > 1) return { kind: "ambiguous", count: running.length }
  return { kind: "none" }
}
