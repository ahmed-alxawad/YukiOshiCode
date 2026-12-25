import type { JobSpec, JobInfo, Plan, UsageReport } from "@yukioshi/agents/types"
import type { AgentSession } from "./session"
import type { AgentNotice } from "./notices"
import type { AgentName, AgentPrompt } from "./prefix"
import { agentName } from "./format"

export type AgentCommandUi = {
  notify(notice: AgentNotice): void
  usage(reports: UsageReport[]): void
  plan(plan: Plan): void
  jobs(): void
  open(target: string): void
}

export type AgentCommandContext = {
  session: AgentSession
  ui: AgentCommandUi
  directory: string
  /** True in plan mode: a task started from here may read but not write. */
  readOnly: boolean
  newId(): string
}

/** Whether the prompt was used up. A false result keeps the text in the prompt. */
export async function runAgentPrompt(prompt: AgentPrompt, context: AgentCommandContext): Promise<boolean> {
  switch (prompt.kind) {
    case "task":
      return startTask(prompt.agent, prompt.task, context)
    case "plan":
      return showPlan(prompt.task, context)
    case "usage":
      return showUsage(context)
    case "jobs":
      context.ui.jobs()
      return true
    case "open":
      context.ui.open(prompt.target)
      return true
  }
}

async function startTask(agent: AgentName, task: string, context: AgentCommandContext) {
  if (task === "") {
    context.ui.notify({
      variant: "warning",
      title: "No task",
      message: "Write the task after the agent name, for example %claude fix the test.",
    })
    return false
  }
  const client = await context.session.client()
  const spec: JobSpec = {
    client_id: context.newId(),
    agent,
    prompt: task,
    cwd: context.directory,
    ...(context.readOnly ? { policy: { access: "read_only", network: false, rules: [] } } : {}),
  }
  const job: JobInfo = await client.call("job.start", spec)
  context.ui.notify({
    variant: "success",
    title: "Agent job started",
    message: `${agentName(job.agent)} job ${job.id} is ${job.state}. Open %jobs to follow it.`,
  })
  return true
}

async function showPlan(task: string, context: AgentCommandContext) {
  const client = await context.session.client()
  const plan = await client.call("plan.preview", { agent: "auto", prompt: task === "" ? undefined : task })
  context.ui.plan(plan)
  return true
}

async function showUsage(context: AgentCommandContext) {
  const client = await context.session.client()
  const reports = await client.call("usage.get", { fresh: true })
  context.ui.usage(reports)
  return true
}
