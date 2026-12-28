import type { AgentInfo, AgentKind, JobInfo, Policy } from "@yukioshi/agents/types"
import type { AgentsClient } from "@yukioshi/agents/api"
import { access, stat } from "node:fs/promises"
import { constants } from "node:fs"
import { agentName, jobStateLabel } from "./format"
import type { ProgramExit } from "../terminal-program"

/** `stopJob` is an idle job: it is stopped first, and its agent lets go of the session once it has ended. */
export type OpenPlan =
  | { ok: true; label: string; program: string; args: string[]; cwd: string; stopJob?: string }
  | { ok: false; message: string }

export type HandOverOutcome = { ok: true } | { ok: false; message: string }

const WORDS: Record<string, AgentKind> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  antigravity: "antigravity",
  opencode: "opencode",
}

// Only a job that has ended is opened: until then its agent may still hold the session.
const ENDED = new Set(["done", "failed", "stopped"])
const END_TIMEOUT_MS = 60_000
const WAIT_SECONDS = 30

/**
 * Which program to run in the terminal for `%open`. A job resumes its own session, with the arguments
 * the backend gives for its agent, and only once it has ended, since two processes must not drive one
 * session.
 */
export async function planOpen(input: {
  target: string
  jobs: JobInfo[]
  agents: AgentInfo[]
  directory: string
  client: Pick<AgentsClient, "call">
}): Promise<OpenPlan> {
  const job = input.jobs.find((item) => item.id === input.target)
  if (job) return planJob(job, input.agents, input.client)

  const kind = WORDS[input.target]
  const agent = kind ? input.agents.find((item) => item.kind === kind) : undefined
  if (agent) return planAgent(agent, input.directory)

  return { ok: false, message: `No job or agent called "${input.target}". Open %jobs to see the jobs.` }
}

async function planJob(job: JobInfo, agents: AgentInfo[], client: Pick<AgentsClient, "call">): Promise<OpenPlan> {
  const name = `${agentName(job.agent)} job ${job.id}`
  if (job.state !== "idle" && !ENDED.has(job.state)) {
    return {
      ok: false,
      message: `${name} is still ${jobStateLabel(job.state)}. Wait until it ends, or stop it in %jobs, then open it.`,
    }
  }
  if (!job.native_session_id) {
    return { ok: false, message: `${name} has no agent session to resume yet. Start a new job instead.` }
  }
  const program = programFor(job.agent, agents)
  if (!program.ok) return program
  let command: { args: string[]; cwd: string }
  try {
    command = await client.call("job.resume_command", { job: job.id })
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error)
    return { ok: false, message: `${name} cannot be opened: ${reason} Open %jobs to see its state, then try again.` }
  }
  const { args, cwd } = command
  if (job.state === "idle") return { ok: true, label: name, program: program.program, args, cwd, stopJob: job.id }
  return { ok: true, label: name, program: program.program, args, cwd }
}

/**
 * Stops a job and returns once it has ended. Waits with the backend's own wait, so that nothing
 * polls. Gives up after a minute, which is then reported, so the caller does not open a live session.
 */
export async function endJob(client: AgentsClient, job: string, options: { timeoutMs?: number } = {}): Promise<void> {
  const deadline = Date.now() + (options.timeoutMs ?? END_TIMEOUT_MS)
  await client.call("job.stop", { job })
  for (;;) {
    const [info] = (await client.call("job.wait", { jobs: [job], seconds: WAIT_SECONDS })) as JobInfo[]
    if (!info) throw new Error(`No job ${job} to end.`)
    if (ENDED.has(info.state)) return
    if (Date.now() >= deadline) {
      throw new Error(`Job ${job} has not ended yet, so it cannot be opened. Try again in a moment.`)
    }
  }
}

function planAgent(agent: AgentInfo, directory: string): OpenPlan {
  const program = programFor(agent.kind, [agent])
  if (!program.ok) return program
  return { ok: true, label: agentName(agent.kind), program: program.program, args: [], cwd: directory }
}

/**
 * Why the program or the folder cannot be used, in words, or undefined when both are there. Checked before
 * a job is stopped, so that a job that cannot be handed over is left as it is.
 */
export async function startProblem(plan: { program: string; cwd: string }): Promise<string | undefined> {
  try {
    await access(plan.program, constants.X_OK)
  } catch {
    return `the program ${plan.program} is not there or cannot be run`
  }
  try {
    if (!(await stat(plan.cwd)).isDirectory()) return `${plan.cwd} is not a folder`
  } catch {
    return `the folder ${plan.cwd} is not there`
  }
  return undefined
}

/**
 * Gives the job's terminal to its program. An idle job is stopped first. If the program cannot start, or ends
 * with an error, the job is resumed when it was stopped, so that a message to it works again; the message says
 * what to do next. `run` gives the terminal to the program and returns how it ended.
 */
export async function handOver(input: {
  client: AgentsClient
  plan: Extract<OpenPlan, { ok: true }>
  policy: () => Promise<Policy>
  run: (plan: Extract<OpenPlan, { ok: true }>) => Promise<ProgramExit>
  leaveDialog: () => void
}): Promise<HandOverOutcome> {
  const label = input.plan.label
  // A second confirm or open while the first hand-over runs would start a second program on the same session.
  if (handingOver.has(label)) return { ok: false, message: `${label} is already being opened.` }
  handingOver.add(label)
  try {
    return await handOverOnce(input)
  } finally {
    handingOver.delete(label)
  }
}

/** The jobs and agents whose hand-over is running, by label. */
const handingOver = new Set<string>()

async function handOverOnce(input: {
  client: AgentsClient
  plan: Extract<OpenPlan, { ok: true }>
  policy: () => Promise<Policy>
  run: (plan: Extract<OpenPlan, { ok: true }>) => Promise<ProgramExit>
  leaveDialog: () => void
}): Promise<HandOverOutcome> {
  const { client, plan } = input
  const label = plan.label
  const stopped = plan.stopJob
  if (stopped) {
    try {
      await endJob(client, stopped)
    } catch (error) {
      return { ok: false, message: `${label} was not opened: ${messageOf(error)}` }
    }
  }
  input.leaveDialog()
  let failure: string
  try {
    const exit = await input.run(plan)
    if (exit.code === 0) return { ok: true }
    failure = `${label} ended with ${exit.signal ? `signal ${exit.signal}` : `exit code ${exit.code}`}.`
  } catch (error) {
    failure = `${label} could not start in the terminal: ${messageOf(error)}.`
  }
  const check = `Check that ${plan.program} runs in ${plan.cwd} by hand, then open it again.`
  if (!stopped) return { ok: false, message: `${failure} The job is as it was. ${check}` }
  try {
    await client.call("job.resume", { job: stopped, policy: await input.policy() })
    return { ok: false, message: `${failure} The job is resumed, so a message to it works. ${check}` }
  } catch (error) {
    return {
      ok: false,
      message: `${failure} The job is stopped and could not be resumed: ${messageOf(error)} Continue it with yukioshi jobs resume ${stopped}.`,
    }
  }
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function programFor(
  kind: AgentKind,
  agents: AgentInfo[],
): { ok: true; program: string } | { ok: false; message: string } {
  const agent = agents.find((item) => item.kind === kind)
  if (agent?.program) return { ok: true, program: agent.program }
  const reason = agent?.problem ?? "it is not installed"
  return {
    ok: false,
    message: `${agentName(kind)} cannot start: ${reason}. Fix that, or set its program under background_agents.programs in yukioshi.json, then try again.`,
  }
}
