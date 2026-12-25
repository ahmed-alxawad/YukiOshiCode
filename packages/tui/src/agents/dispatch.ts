import type { JobSpec, JobInfo, Plan, Policy, UsageReport } from "@yukioshi/agents/types"
import type { PermissionMode } from "../context/permission"
import type { AgentSession } from "./session"
import type { AgentNotice } from "./notices"
import type { AgentName, AgentPrompt } from "./prefix"
import { agentName } from "./format"

/** The agents setting and the policy of new jobs, as the server computes them for this session. */
export type JobSetup = {
  readonly enabled: boolean
  readonly reservePercent: number
  readonly limits: { readonly minutes: number; readonly turns: number; readonly costUsd: number | null }
  readonly policy: Policy
}

/**
 * "used": the prompt was done and the text is cleared. "kept": it did not run, the text stays
 * for a fix. "ordinary": agents are off, so the text goes to the model as any other text.
 */
export type AgentPromptOutcome = "used" | "kept" | "ordinary"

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
  /** The session the prompt was typed in, when there is one. Jobs need its permission rules. */
  sessionID: string | undefined
  /** The permission mode the prompt shows. A new conversation has no mode of its own, see startTask. */
  mode: PermissionMode
  /** Whether the prompt carries attachments, which an agent task cannot take. */
  attachments: boolean
  /** Reads the setup from the server. Throws when it cannot be read, so no job starts blind. */
  setup(): Promise<JobSetup>
  newId(): string
}

export async function runAgentPrompt(prompt: AgentPrompt, context: AgentCommandContext): Promise<AgentPromptOutcome> {
  const setup = await context.setup()
  if (!setup.enabled) return "ordinary"
  if (prompt.kind === "task" || prompt.kind === "plan") {
    if (context.attachments)
      return notAccepted(context, "Agents take text only", "Remove the attachments to send this prompt.")
  }
  return (await runPrompt(prompt, setup, context)) ? "used" : "kept"
}

function notAccepted(context: AgentCommandContext, title: string, message: string): AgentPromptOutcome {
  context.ui.notify({ variant: "warning", title, message })
  return "kept"
}

async function runPrompt(prompt: AgentPrompt, setup: JobSetup, context: AgentCommandContext): Promise<boolean> {
  switch (prompt.kind) {
    case "task":
      return startTask(prompt.agent, prompt.task, setup, context)
    case "plan":
      return showPlan(prompt.task, setup, context)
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

async function startTask(agent: AgentName, task: string, setup: JobSetup, context: AgentCommandContext) {
  if (task === "") {
    context.ui.notify({
      variant: "warning",
      title: "No task",
      message: "Write the task after the agent name, for example %claude fix the test.",
    })
    return false
  }
  // Without a session the job gets the default mode of the server, which is stricter than every mode
  // but plan. Plan mode must hold for the job too, so it waits for a message in the session.
  if (context.sessionID === undefined && context.mode === "plan") {
    context.ui.notify({
      variant: "warning",
      title: "Plan mode needs a message first",
      message: "Send a message in this session first, so that the job is held to plan mode.",
    })
    return false
  }
  const client = await context.session.client()
  const spec: JobSpec = {
    client_id: context.newId(),
    agent,
    prompt: task,
    cwd: context.directory,
    policy: setup.policy,
    limits: { minutes: setup.limits.minutes, turns: setup.limits.turns, cost_usd: setup.limits.costUsd },
  }
  const job: JobInfo = await client.call("job.start", spec)
  context.ui.notify({
    variant: "success",
    title: "Agent job started",
    message: `${agentName(job.agent)} job ${job.id} is ${job.state}. Open %jobs to follow it.`,
  })
  return true
}

async function showPlan(task: string, setup: JobSetup, context: AgentCommandContext) {
  const client = await context.session.client()
  const reserve = setup.reservePercent
  const plan = await client.call("plan.preview", {
    agent: "auto",
    prompt: task === "" ? undefined : task,
    reserve: { claude: reserve, codex: reserve, antigravity: reserve, opencode: reserve },
  })
  context.ui.plan(plan)
  return true
}

async function showUsage(context: AgentCommandContext) {
  const client = await context.session.client()
  const reports = await client.call("usage.get", { fresh: true })
  context.ui.usage(reports)
  return true
}
