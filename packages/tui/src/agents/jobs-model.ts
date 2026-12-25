import type { Answer, JobInfo, JobState, Request } from "@yukioshi/agents/types"
import { agentName, formatResetIn, jobStateLabel } from "./format"

export type JobAction = "read" | "send" | "answer" | "stop" | "open"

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
    title: option.label,
    answer: { decision: "reply" as const, scope: "once" as const, option: option.id, text: null },
  }))
  return [...options, { title: "Type a reply", answer: "text" }]
}

export function jobOptions(jobs: JobInfo[], now: number) {
  return jobs.map((job) => {
    const reset = job.state === "held" ? `, ${formatResetIn(job.held_until, now)}` : ""
    return {
      title: job.title ?? `${agentName(job.agent)} job`,
      value: job,
      description: `${job.id} · ${jobStateLabel(job.state)}${reset}`,
    }
  })
}
