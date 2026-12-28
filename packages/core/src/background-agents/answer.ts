import type { FileChange, JobInfo, JobResult } from "@yukioshi/agents"
import { renderJob, renderJobs } from "./format"

/** Characters of a result the model reads at once, about 1,000 tokens. The whole text stays in the store. */
export const TEXT_LIMIT = 4000
const FILE_LIMIT = 20
const JOB_LIMIT = 20

export type BriefAction = "start" | "send" | "wait" | "read" | "stop"
export type Brief = JobInfo | JobInfo[] | [JobInfo, JobResult]

/**
 * What the model tool answers, as short plain text. The model pays for every character of it, so it
 * gets the state, the requests and the result, and none of the fields the backend also sends.
 */
export function briefAnswer(action: BriefAction, value: Brief): string {
  if (action === "wait") return briefJobs(value as JobInfo[])
  if (action === "read") {
    const [info, result] = value as [JobInfo, JobResult]
    return briefRead(info, result)
  }
  return renderJob(value as JobInfo)
}

/** A list for the model: at most JOB_LIMIT jobs, and one line for the rest. */
function briefJobs(jobs: JobInfo[]): string {
  const left = jobs.length - JOB_LIMIT
  if (left <= 0) return renderJobs(jobs)
  return `${renderJobs(jobs.slice(0, JOB_LIMIT))}\n${left} more jobs`
}

function briefRead(info: JobInfo, result: JobResult): string {
  const lines = [renderJob(info)]
  if (result.text) lines.push(cutText(result.text, info.id))
  for (const file of result.files.slice(0, FILE_LIMIT)) lines.push(changed(file))
  const left = result.files.length - FILE_LIMIT
  if (left > 0) lines.push(`${left} more files`)
  if (result.error && result.error !== info.error) lines.push(`error: ${result.error}`)
  return lines.join("\n")
}

function cutText(text: string, job: string): string {
  if (text.length <= TEXT_LIMIT) return text
  const left = text.length - TEXT_LIMIT
  return `${text.slice(0, TEXT_LIMIT)}\n[cut: ${left} more characters. yukioshi agents result ${job} has all of them.]`
}

function changed(file: FileChange): string {
  return `${file.kind} ${file.path}`
}
