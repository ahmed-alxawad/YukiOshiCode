// `yukioshi jobs usage [agent] [--fresh]`: what each agent's limits are now, and what a job cost. The numbers come from the
// backend only; nothing here guesses one. An unknown value is "unknown", never 0, and an old value shows its age.
import { AgentsError, type AgentChoice, type AgentKind, type AgentsClient, type JobCost, type UsageReport, type UsageWindow } from "@yukioshi/agents"
import { plain } from "@yukioshi/core/background-agents/format"

const METHOD_NOT_FOUND = -32601
const MINUTE_MS = 60_000
const HOUR_MS = 60 * MINUTE_MS

export interface UsageView {
  readonly reports: UsageReport[]
  /** The measured job costs, or null when the backend is older and does not report them. */
  readonly costs: JobCost[] | null
}

const AGENT_TITLES: Record<AgentKind, string> = {
  claude: "Claude Code",
  codex: "Codex",
  antigravity: "Antigravity",
  opencode: "OpenCode",
}

export function agentTitle(agent: AgentKind): string {
  return AGENT_TITLES[agent] ?? plain(String(agent))
}

/** The reading of the limits, from the backend (`usage.get`), and the job costs of its watch snapshot (`usage.watch`). */
export async function readUsage(client: AgentsClient, agent: AgentChoice | undefined, fresh: boolean): Promise<UsageView> {
  const reports = await client.call("usage.get", { agent, fresh })
  const costs = await usageCosts(client)
  return {
    reports,
    costs: costs === null || agent === undefined || agent === "auto" ? costs : costs.filter((cost) => cost.agent === agent),
  }
}

/** The job costs as the backend has them. A backend that predates the watch does not report them: null, not an empty list. */
async function usageCosts(client: AgentsClient): Promise<JobCost[] | null> {
  try {
    // `on: false` asks for the snapshot without counting as an open window.
    const snapshot = await client.call("usage.watch", { on: false })
    return Array.isArray(snapshot?.costs) ? snapshot.costs : []
  } catch (error) {
    if (error instanceof AgentsError && error.rpcCode === METHOD_NOT_FOUND) return null
    throw error
  }
}

/** "just now", "5 min ago", "3 h ago", "2 d ago"; a read time after `now` (a clock change) is not guessed at. */
export function formatAge(fetched: number, now: number): string {
  const elapsed = now - fetched
  if (elapsed < 0) return "at an unknown time"
  if (elapsed < MINUTE_MS) return "just now"
  if (elapsed < HOUR_MS) return `${Math.floor(elapsed / MINUTE_MS)} min ago`
  if (elapsed < 48 * HOUR_MS) return `${Math.floor(elapsed / HOUR_MS)} h ago`
  return `${Math.floor(elapsed / (24 * HOUR_MS))} d ago`
}

/** "resets in 2h 10m", "resets in 3d 4h", or "reset time unknown". */
export function formatReset(resetsAt: number | null | undefined, now: number): string {
  if (resetsAt === null || resetsAt === undefined) return "reset time unknown"
  const minutes = Math.ceil((resetsAt - now) / MINUTE_MS)
  if (minutes <= 0) return "resets now"
  if (minutes < 60) return `resets in ${minutes}m`
  const hours = Math.floor(minutes / 60)
  if (hours < 48) return `resets in ${hours}h ${minutes % 60}m`
  return `resets in ${Math.floor(hours / 24)}d ${hours % 24}h`
}

function windowLine(window: UsageWindow, now: number): string {
  const name = plain(window.name) + (window.model ? ` (${plain(window.model)})` : "")
  return `  ${name}: ${Math.round(window.percent_left)}% left, ${formatReset(window.resets_at, now)}`
}

function costLine(cost: JobCost): string {
  const model = cost.model ? plain(cost.model) : "any model"
  const share =
    cost.percent_avg === null
      ? "share of the limit not measured"
      : `${cost.percent_avg}% of ${cost.window ? plain(cost.window) : "the limit"} each`
  return `  ${agentTitle(cost.agent)}, ${model}: ${cost.jobs} measured job${cost.jobs === 1 ? "" : "s"}, about ${cost.tokens_avg} tokens and ${share}`
}

/** The text of `jobs usage`: each agent's windows (the 5 hour, the week and the per-model ones), then the job costs. */
export function renderUsage(view: UsageView, now: number): string {
  const lines: string[] = []
  if (view.reports.length === 0) lines.push("No usage reading.")
  for (const report of view.reports) {
    lines.push(`${agentTitle(report.agent)}: from ${plain(report.source)}, read ${formatAge(report.fetched, now)}`)
    if (report.note) lines.push(`  ${plain(report.note)}`)
    if (report.error) lines.push(`  Last read failed: ${plain(report.error)}. The values below are the older ones.`)
    if (report.windows.length === 0) lines.push("  unknown: no window was read")
    for (const window of report.windows) lines.push(windowLine(window, now))
  }
  lines.push("")
  if (view.costs === null) lines.push("Job costs: not reported by this agent backend (it is older than this YukiOshi Code).")
  else if (view.costs.length === 0) lines.push("Job costs: no measured jobs yet.")
  else lines.push("Job costs (measured jobs):", ...view.costs.map(costLine))
  return lines.join("\n")
}
