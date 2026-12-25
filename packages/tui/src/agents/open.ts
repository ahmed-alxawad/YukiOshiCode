import type { AgentInfo, AgentKind, JobInfo } from "@yukioshi/agents/types"
import { agentName, jobStateLabel } from "./format"

export type OpenPlan =
  | { ok: true; label: string; program: string; args: string[]; cwd: string }
  | { ok: false; message: string }

const WORDS: Record<string, AgentKind> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  antigravity: "antigravity",
  opencode: "opencode",
}

const ACTIVE = new Set(["starting", "working", "waiting"])

/**
 * Which program to run in the terminal for `%open`. A job resumes its own session
 * where the agent supports that, and only when no turn is running, since two
 * processes must not drive one session.
 */
export function planOpen(input: {
  target: string
  jobs: JobInfo[]
  agents: AgentInfo[]
  directory: string
}): OpenPlan {
  const job = input.jobs.find((item) => item.id === input.target)
  if (job) return planJob(job, input.agents)

  const kind = WORDS[input.target]
  const agent = kind ? input.agents.find((item) => item.kind === kind) : undefined
  if (agent) return planAgent(agent, input.directory)

  return { ok: false, message: `No job or agent called "${input.target}". Open %jobs to see the jobs.` }
}

function planJob(job: JobInfo, agents: AgentInfo[]): OpenPlan {
  const name = `${agentName(job.agent)} job ${job.id}`
  if (ACTIVE.has(job.state)) {
    return { ok: false, message: `${name} is ${jobStateLabel(job.state)}. Stop it or wait, then open it.` }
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
  return { ok: true, label: name, program: program.program, args, cwd: job.worktree ?? job.cwd }
}

function planAgent(agent: AgentInfo, directory: string): OpenPlan {
  const program = programFor(agent.kind, [agent])
  if (!program.ok) return program
  return { ok: true, label: agentName(agent.kind), program: program.program, args: [], cwd: directory }
}

function programFor(kind: AgentKind, agents: AgentInfo[]): { ok: true; program: string } | { ok: false; message: string } {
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
