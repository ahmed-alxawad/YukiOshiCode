import type { AgentInfo, JobInfo, JobResult, Network, Plan, UsageReport } from "@yukioshi/agents"
import { plain } from "@yukioshi/util/plain"

type WaitingRequest = JobInfo["requests"][number]

// Lives in util so that TUI Mini, which must not depend on core, can use it too.
export { plain }

/** Every name a waiting request touches: the complete list when the backend sent one, else its one target. */
export function requestFiles(request: Pick<WaitingRequest, "target" | "targets">): string[] {
  if (request.targets) return request.targets
  return request.target ? [request.target] : []
}

/** Plain text for people. `--json` prints the answer as it came from the backend instead. */
export function renderAgents(agents: AgentInfo[]): string {
  if (agents.length === 0) return "No agent is known to the backend."
  return agents
    .map((agent) => {
      const version = plain(agent.version ?? "not installed")
      const status = plain(agent.problem ?? "ready")
      return `${plain(agent.kind).padEnd(12)} ${version.padEnd(16)} ${status}`
    })
    .join("\n")
}

/** The network level in words. `full` is named as the user's own choice, so it is not mistaken for the default. */
export function networkLabel(level: Network): string {
  if (level === "off") return "off (no network)"
  if (level === "service") return "service (only the hosts its agent needs)"
  return "full (everything it can reach, your own choice)"
}

/** The words for the states a person waits on. Other states are shown as the backend names them. */
const STATE_WORDS: Partial<Record<JobInfo["state"], string>> = {
  held: "held until the quota resets",
}

export function renderJob(job: JobInfo): string {
  const state = STATE_WORDS[job.state] ?? job.state
  const lines = [`${plain(job.id)}  ${plain(job.agent)}  ${state}${job.title ? `  ${plain(job.title)}` : ""}`]
  if (job.network !== undefined) lines.push(`  network: ${networkLabel(job.network)}`)
  if (job.only_outer_sandbox) lines.push("  protection: only YukiOshi's sandbox (the agent's own cannot start here)")
  for (const request of job.requests) {
    lines.push(`  needs an answer: ${plain(request.title)} (request ${plain(request.id)})`)
    for (const file of requestFiles(request)) lines.push(`    ${plain(file)}`)
  }
  if (job.error) lines.push(`  error: ${plain(job.error)}`)
  return lines.join("\n")
}

export function renderJobs(jobs: JobInfo[]): string {
  if (jobs.length === 0) return "No job."
  return jobs.map(renderJob).join("\n")
}

export function renderResult(result: JobResult): string {
  const lines = [`${plain(result.job)}  ${result.state}`]
  if (result.text) lines.push(plain(result.text))
  if (result.error) lines.push(`error: ${plain(result.error)}`)
  lines.push(...reportedFiles(result))
  return lines.join("\n")
}

/**
 * The file lines of a result. Only the file edits the agent reported are listed: a file a shell command changed is
 * not, so the label does not claim to be every changed file.
 */
export function reportedFiles(result: JobResult): string[] {
  if (result.files.length === 0) return []
  return ["Files the agent reported editing:", ...result.files.map((file) => `  ${file.kind} ${plain(file.path)}`)]
}

export function renderUsage(reports: UsageReport[]): string {
  if (reports.length === 0) return "No usage reading."
  return reports
    .map((report) => {
      const windows = report.windows.map((window) => `${plain(window.name)} ${window.percent_left}% left`).join(", ")
      return `${plain(report.agent).padEnd(12)} ${windows || "no reading"}  (${plain(report.source)})`
    })
    .join("\n")
}

export function renderPlan(plan: Plan): string {
  const model = plan.model ? ` ${plain(plan.model)}` : ""
  const lines = [`${plain(plan.agent)}${model}: ${plain(plan.reason)}`]
  for (const other of plan.others) lines.push(`  not ${plain(other.agent)}: ${plain(other.why_not)}`)
  return lines.join("\n")
}
