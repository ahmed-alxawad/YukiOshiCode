import type { JobInfo, JobState } from "@yukioshi/agents/types"
import { plain } from "@yukioshi/core/background-agents/format"
import { agentName, jobStateLabel } from "./format"

export type AgentNotice = {
  variant: "info" | "success" | "warning" | "error"
  title: string
  message: string
}

/** The states a user should hear about without opening %jobs. */
const NOTIFIED: Partial<Record<JobState, AgentNotice["variant"]>> = {
  waiting: "warning",
  idle: "info",
  done: "success",
  failed: "error",
  stopped: "info",
}

export function noticeForState(job: JobInfo, state: JobState): AgentNotice | undefined {
  const variant = NOTIFIED[state]
  if (!variant) return undefined
  const who = `${agentName(job.agent)} job ${job.id}`
  if (state === "waiting") {
    return { variant, title: "Agent needs an answer", message: `${who} is waiting. Open %jobs to answer.` }
  }
  if (state === "failed" && job.error) {
    return { variant, title: `${agentName(job.agent)} job failed`, message: `${plain(job.error)}. Open %jobs for the details.` }
  }
  return { variant, title: `Agent job ${jobStateLabel(state)}`, message: `${who} is ${jobStateLabel(state)}.` }
}
