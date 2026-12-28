import { plain } from "@yukioshi/core/background-agents/format"
import { activeJobs } from "@yukioshi/core/background-agents/list"
import type { JobSpec, JobInfo, Plan, Policy, SessionChoice, SessionListing, UsageReport } from "@yukioshi/agents/types"
// The modes of the session, as context/session-permission-mode.ts names them. Kept here, so that this module (which the
// server tests import) does not pull the TUI's components into a program that has no JSX settings.
type SessionPermissionMode = "manual" | "auto" | "auto-all" | "plan" | "review"

// The backend knows four modes. "review" is a mode of the 2.6.7 session only: it is not sent to the agents.
// Mapped to "manual" by backendModeOf, the safest of the four.
type PermissionMode = Exclude<SessionPermissionMode, "review">

export function backendModeOf(mode: SessionPermissionMode): PermissionMode {
  return mode === "review" ? "manual" : mode
}
import type { AgentSession } from "./session"
import type { AgentNotice } from "./notices"
import type { AgentName, AgentPrompt, NamedAgent, TaskSession } from "./prefix"
import { agentName } from "./format"
import { mentionTarget, sendModeFor } from "./jobs-model"
import { PausedError } from "@yukioshi/core/background-agents/pause"

/** The agents setting and the policy of new jobs, as the server computes them for this session. */
export type JobSetup = {
  readonly enabled: boolean
  readonly blocked?: AgentBlock
  readonly reservePercent: number
  readonly limits: { readonly minutes: number; readonly turns: number; readonly costUsd: number | null }
  readonly policy: Policy
}

/**
 * "used": the prompt was done and the text is cleared. "kept": it did not run, the text stays
 * for a fix and the user is told why. An agent prompt never goes to the model.
 * "none": only for `@name` text that names no job. It is ordinary text, and the caller sends it to the model as usual.
 */
export type AgentPromptOutcome = "used" | "kept" | "none"

/** Why agents may not start here, as the server's setup says. */
export type AgentBlock = "off" | "no-backend" | "untrusted"

/** What the user answered when asked to trust the folder. "home": not asked, the folder is the home folder. */
export type TrustAnswer = "trusted" | "refused" | "home"

// These show something and start nothing in the folder, so they need no trust.
const READ_ONLY: ReadonlySet<AgentPrompt["kind"]> = new Set(["usage", "jobs", "plan"])

const HOME_NOTICE = {
  title: "Open a project first",
  message:
    "An agent may change every file in the folder it works in, so none starts in your home folder. Go to a project folder, run `yukioshi` there and send the prompt again.",
}

/** The message that tells the user why a `%` prompt did not run, and what to do. */
export function blockedNotice(block: AgentBlock | undefined): { readonly title: string; readonly message: string } {
  if (block === "untrusted")
    return {
      title: "Project not trusted",
      message:
        "Background agents do not run in an untrusted project. Run `yukioshi trust <project folder>`, then send the prompt again. The trust takes effect at once; no server restart is needed.",
    }
  if (block === "no-backend")
    return {
      title: "No agent backend",
      message: "No agent backend program is available in this build. Set YUKIOSHI_AGENTD to its path, then send the prompt again.",
    }
  return {
    title: "Background agents are off",
    message: "Turn them on with the background_agents setting (enabled), then send the prompt again.",
  }
}

export type AgentCommandUi = {
  notify(notice: AgentNotice): void
  usage(reports: UsageReport[]): void
  plan(plan: Plan): void
  jobs(): void
  open(target: string): void
}

export type AgentCommandContext = {
  /** The usage this window watches, when it watches. */
  watchedUsage?: () => UsageReport[]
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
  /** Asks the user to trust the folder. Only the user can answer. */
  trust(): Promise<TrustAnswer>
  newId(): string
}

export async function runAgentPrompt(prompt: AgentPrompt, context: AgentCommandContext): Promise<AgentPromptOutcome> {
  try {
    return await routeAgentPrompt(prompt, context)
  } catch (error) {
    // The pause refuses new work in the session client (see pausedClient). The text stays for the user, with the reason.
    if (error instanceof PausedError) return notAccepted(context, "Background agents are paused", error.message)
    throw error
  }
}

async function routeAgentPrompt(prompt: AgentPrompt, context: AgentCommandContext): Promise<AgentPromptOutcome> {
  // A wrong form needs no backend: the message says the right form, and the text stays.
  if (prompt.kind === "invalid") return notAccepted(context, "Not a valid form", prompt.message)
  // Read before the setup: a message can only go to a job that exists, and a `@file` mention must reach the model
  // even when agents are off.
  if (prompt.kind === "message") return messageJob(prompt, context)
  let setup = await context.setup()
  if (setup.blocked === "untrusted" && !READ_ONLY.has(prompt.kind)) {
    const answer = await context.trust()
    if (answer === "home") return notAccepted(context, HOME_NOTICE.title, HOME_NOTICE.message)
    if (answer === "trusted") setup = await context.setup()
  }
  // The prompt never goes to the model: when agents cannot start, the user is told why and the text stays.
  if (!setup.enabled && !(setup.blocked === "untrusted" && READ_ONLY.has(prompt.kind))) {
    const notice = blockedNotice(setup.blocked)
    return notAccepted(context, notice.title, notice.message)
  }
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
      return startTask(prompt.agent, prompt.task, prompt.session, prompt.isolation, setup, context)
    case "pick":
      return showSessions(prompt.agent, context)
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
    case "invalid":
      // runAgentPrompt answers this form before the setup is read.
      return false
    case "message":
      // runAgentPrompt sends this form before the setup is read (see messageJob).
      return false
  }
}

/**
 * Sends `@name text` to the running job it names, the same way the jobs dialog sends a message. The text goes to
 * the job only; nothing is added to the model's input. When no job matches, the prompt is not used.
 */
async function messageJob(prompt: { target: string; text: string }, context: AgentCommandContext): Promise<AgentPromptOutcome> {
  const client = await context.session.client()
  const jobs = await activeJobs(client)
  // Only the jobs that have not ended are listed: a job named by its id may have ended.
  if (!jobs.some((job) => job.id === prompt.target)) {
    const found = (await client.call("job.get", { job: prompt.target }).catch(() => undefined)) as JobInfo | undefined
    if (found?.id === prompt.target) jobs.push(found)
  }
  const target = mentionTarget(jobs, prompt.target)
  if (target.kind === "none") return "none"
  if (context.attachments)
    return notAccepted(context, "Agents take text only", "Remove the attachments to send this message.")
  if (target.kind === "ended")
    return notAccepted(context, "The job has ended", `${target.job.id} has ended, so the message was not sent. Open %jobs to read its result.`)
  if (target.kind === "ambiguous")
    return notAccepted(context, "More than one job matches", `${target.count} ${prompt.target} jobs are running. Send to one by its id, from %jobs.`)
  const setup = await context.setup()
  await client.call("job.send", {
    job: target.job.id,
    text: prompt.text,
    mode: sendModeFor(target.job.state),
    policy: setup.policy,
  })
  context.ui.notify({ variant: "info", title: "Message sent", message: `Sent to job ${target.job.id}.` })
  return "used"
}

async function startTask(
  agent: AgentName,
  task: string,
  session: TaskSession | undefined,
  isolation: "docker" | undefined,
  setup: JobSetup,
  context: AgentCommandContext,
) {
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
    session: sessionChoice(session),
    // Sent only when the user typed --docker: the job's own default is the sandbox, and nothing else may ask for a container.
    ...(isolation === undefined ? {} : { isolation }),
  }
  const job: JobInfo = await client.call("job.start", spec)
  context.ui.notify({
    variant: "success",
    title: "Agent job started",
    message: `${agentName(job.agent)} job ${job.id} is ${job.state}. Open %jobs to follow it.`,
  })
  // The user's own choice of agent stands: it is only said when that agent is close to a limit.
  if (agent !== "auto") warnNearLimit(job, context)
  return true
}

/** At or below this share left of any window that counts for the job, the user is warned. */
const NEAR_LIMIT_PERCENT = 20

/** Says it from what this window already watches: no call to the backend. */
function warnNearLimit(job: JobInfo, context: AgentCommandContext) {
  const window = (context.watchedUsage?.() ?? [])
    .filter((report) => report.agent === job.agent)
    .flatMap((report) => report.windows)
    .filter((item) => item.model === null || item.model === job.model)
    .toSorted((a, b) => a.percent_left - b.percent_left)[0]
  if (!window || window.percent_left > NEAR_LIMIT_PERCENT) return
  context.ui.notify({
    variant: "warning",
    title: `${agentName(job.agent)} is close to its limit`,
    message: `${plain(window.name)}: ${Math.round(window.percent_left)}% left. The job runs as you chose.`,
  })
}

/** The session the server is asked for. Without a flag the folder's session is continued. */
function sessionChoice(session: TaskSession | undefined): SessionChoice {
  return session ?? "continue"
}

/** Lists the sessions of the folder. The server says when the list is only YukiOshi's own jobs. */
async function showSessions(agent: NamedAgent, context: AgentCommandContext) {
  const client = await context.session.client()
  const listing: SessionListing = await client.call("session.list", { agent, folder: context.directory })
  // A session that changed within the last minute may be open in the user's own agent: it is marked, and starting it
  // needs --fork (a new session from it) or --take (take it over). The server refuses it without one of them.
  const rows = listing.sessions.map(
    (item) => `${plain(item.id)}${item.title ? `  ${plain(item.title)}` : ""}${item.possibly_in_use ? "  (may be open elsewhere)" : ""}`,
  )
  const source = listing.agent_lists
    ? `${agentName(agent)} lists these sessions of this folder.`
    : `${agentName(agent)} has no session list here, so these are the sessions YukiOshi ran in this folder.`
  context.ui.notify({
    variant: "info",
    title: "Sessions of this folder",
    message:
      rows.length === 0
        ? `None yet. ${source}`
        : `${source}\n${rows.join("\n")}\nUse %${agent} --session <id> <text> to continue one. For a session marked as may be open elsewhere, add --fork (a new session from it) or --take (take it over).`,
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
