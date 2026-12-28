import { plain } from "@yukioshi/core/background-agents/format"
import type { AgentChoice, AgentKind, JobState, Millis, Plan, UsageReport, UsageWindow } from "@yukioshi/agents/types"

const AGENT_NAMES: Record<AgentKind | AgentChoice, string> = {
  auto: "auto",
  claude: "Claude Code",
  codex: "Codex",
  antigravity: "Antigravity",
  opencode: "OpenCode",
}

const STATE_LABELS: Record<JobState, string> = {
  queued: "queued",
  starting: "starting",
  working: "working",
  waiting: "waiting for an answer",
  idle: "idle",
  held: "held until the quota resets",
  done: "done",
  failed: "failed",
  stopped: "stopped",
}

export function agentName(agent: AgentKind | AgentChoice) {
  return AGENT_NAMES[agent]
}

export function jobStateLabel(state: JobState) {
  return STATE_LABELS[state]
}

/** "resets in 2h 10m", "resets in 3d 4h", or a short word when the time is unknown or passed. */
export function formatResetIn(resetsAt: Millis | null | undefined, now: Millis) {
  if (resetsAt === null || resetsAt === undefined) return "reset time unknown"
  const minutes = Math.ceil((resetsAt - now) / 60_000)
  if (minutes <= 0) return "resets now"
  if (minutes < 60) return `resets in ${minutes}m`
  const hours = Math.floor(minutes / 60)
  if (hours < 48) return `resets in ${hours}h ${minutes % 60}m`
  return `resets in ${Math.floor(hours / 24)}d ${hours % 24}h`
}

export function formatWindow(window: UsageWindow, now: Millis) {
  const scope = window.model ? ` (${window.model})` : ""
  return `${plain(window.name)}${plain(scope)}: ${Math.round(window.percent_left)}% left, ${formatResetIn(window.resets_at, now)}`
}

export function formatUsageSource(report: UsageReport) {
  const note = report.note ? ` ${plain(report.note)}` : ""
  return `${agentName(report.agent)}: from ${plain(report.source)}${note}`
}

export function formatPlan(plan: Plan) {
  const model = plan.model ? ` with ${plan.model}` : ""
  const effort = plan.effort ? ` (${plan.effort} effort)` : ""
  const lines = [`${agentName(plan.agent)}${model}${effort}`, plan.reason]
  for (const other of plan.others) {
    const left = other.percent_left === null ? "" : ` (${Math.round(other.percent_left)}% left)`
    lines.push(`Not ${agentName(other.agent)}${left}: ${other.why_not}`)
  }
  // The backend's words, some of them quoted from an agent: made plain before they reach the terminal.
  return plain(lines.join("\n"))
}

/** A toast whose text may quote the backend, an agent or a file: control characters are shown, not sent. */
export function plainNotice<T extends { title?: string; message: string }>(notice: T): T {
  return { ...notice, ...(notice.title === undefined ? {} : { title: plain(notice.title) }), message: plain(notice.message) }
}
