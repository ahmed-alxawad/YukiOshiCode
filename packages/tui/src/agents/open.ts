import type { AgentInfo, AgentKind, JobInfo } from "@yukioshi/agents/types"
import type { AgentsClient } from "@yukioshi/agents/api"
import { agentName, jobStateLabel } from "./format"

/** `stopJob` is an idle job: it is stopped first, and its agent lets go of the session once it has ended. */
export type OpenPlan =
  | { ok: true; program: string; args: string[]; cwd: string; stopJob?: string }
  | { ok: false; message: string }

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
 * Which program to run in the terminal for `%open`. A job resumes its own session
 * where the agent supports that, and only once it has ended, since two processes
 * must not drive one session.
 */
export function planOpen(input: { target: string; jobs: JobInfo[]; agents: AgentInfo[]; directory: string }): OpenPlan {
  const job = input.jobs.find((item) => item.id === input.target)
  if (job) return planJob(job, input.agents)

  const kind = WORDS[input.target]
  const agent = kind ? input.agents.find((item) => item.kind === kind) : undefined
  if (agent) return planAgent(agent, input.directory)

  return { ok: false, message: `No job or agent called "${input.target}". Open %jobs to see the jobs.` }
}

function planJob(job: JobInfo, agents: AgentInfo[]): OpenPlan {
  const name = `${agentName(job.agent)} job ${job.id}`
  if (job.state !== "idle" && !ENDED.has(job.state)) {
    return {
      ok: false,
      message: `${name} is ${jobStateLabel(job.state)}. Open it after it has ended, so that its agent lets go of the session.`,
    }
  }
  if (!job.native_session_id) {
    return { ok: false, message: `${name} has no agent session to resume yet.` }
  }
  const args = resumeArgs(job.agent, job.native_session_id)
  if (!args) {
    return { ok: false, message: `${agentName(job.agent)} cannot resume a job in its own terminal yet.` }
  }
  const program = programFor(job.agent, agents)
  if (!program.ok) return program
  const cwd = job.worktree ?? job.cwd
  if (job.state === "idle") return { ok: true, program: program.program, args, cwd, stopJob: job.id }
  return { ok: true, program: program.program, args, cwd }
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
  return { ok: true, program: program.program, args: [], cwd: directory }
}

function programFor(
  kind: AgentKind,
  agents: AgentInfo[],
): { ok: true; program: string } | { ok: false; message: string } {
  const agent = agents.find((item) => item.kind === kind)
  if (agent?.program) return { ok: true, program: agent.program }
  const reason = agent?.problem ?? "it is not installed"
  return { ok: false, message: `${agentName(kind)} cannot start: ${reason}.` }
}

/** The flags that resume a session in the agent's own terminal. Agents not listed here cannot. */
function resumeArgs(kind: AgentKind, session: string): string[] | undefined {
  if (kind === "claude") return [`--resume=${session}`]
  if (kind === "codex") return ["resume", session]
  return undefined
}
