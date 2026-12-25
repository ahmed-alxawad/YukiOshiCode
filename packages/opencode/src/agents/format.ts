import type { AgentInfo, JobInfo, JobResult, Plan, UsageReport } from "@yukioshi/agents"

/** Plain text for people. `--json` prints the answer as it came from the backend instead. */
export function renderAgents(agents: AgentInfo[]): string {
  if (agents.length === 0) return "No agent is known to the backend."
  return agents
    .map((agent) => {
      const version = agent.version ?? "not installed"
      const status = agent.problem ?? "ready"
      return `${agent.kind.padEnd(12)} ${version.padEnd(16)} ${status}`
    })
    .join("\n")
}

export function renderJob(job: JobInfo): string {
  const lines = [`${job.id}  ${job.agent}  ${job.state}${job.title ? `  ${job.title}` : ""}`]
  for (const request of job.requests) {
    lines.push(`  needs an answer: ${request.title} (request ${request.id})`)
  }
  if (job.error) lines.push(`  error: ${job.error}`)
  return lines.join("\n")
}

export function renderJobs(jobs: JobInfo[]): string {
  if (jobs.length === 0) return "No job."
  return jobs.map(renderJob).join("\n")
}

export function renderResult(result: JobResult): string {
  const lines = [`${result.job}  ${result.state}`]
  if (result.text) lines.push(result.text)
  if (result.error) lines.push(`error: ${result.error}`)
  for (const file of result.files) lines.push(`${file.kind} ${file.path}`)
  return lines.join("\n")
}

export function renderUsage(reports: UsageReport[]): string {
  if (reports.length === 0) return "No usage reading."
  return reports
    .map((report) => {
      const windows = report.windows.map((window) => `${window.name} ${window.percent_left}% left`).join(", ")
      return `${report.agent.padEnd(12)} ${windows || "no reading"}  (${report.source})`
    })
    .join("\n")
}

export function renderPlan(plan: Plan): string {
  const model = plan.model ? ` ${plan.model}` : ""
  const lines = [`${plan.agent}${model}: ${plan.reason}`]
  for (const other of plan.others) lines.push(`  not ${other.agent}: ${other.why_not}`)
  return lines.join("\n")
}
