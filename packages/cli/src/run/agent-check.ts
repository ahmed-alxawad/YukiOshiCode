import { Effect } from "effect"
import type { YukiOshiClient } from "@yukioshi/client/promise"
import { waitForPlugins } from "../services/plugin-startup"

type AgentEntry = { readonly id: string; readonly name: string; readonly mode: string; readonly hidden?: boolean }

/**
 * The agent that `--agent <name>` (and a scheduled job's agent) names. An exact id wins; otherwise the display name
 * matches ignoring upper and lower case. Refused: an unknown name (it never runs the task in another mode, such as
 * build), an ambiguous name, and a subagent, which cannot start a session. The primary agents are listed as the choices.
 */
export function matchAgent(name: string, agents: readonly AgentEntry[]): { entry: AgentEntry } | { problem: string } {
  const primary = agents.filter((agent) => agent.mode !== "subagent" && !agent.hidden).map((agent) => agent.name)
  const available = primary.length ? ` Available: ${primary.join(", ")}.` : ""
  const hint = " Run `yukioshi agent list` to see all agents, or pass one of these to --agent."
  const byID = agents.find((agent) => agent.id === name)
  const named = byID ? [] : agents.filter((agent) => agent.name.toLowerCase() === name.toLowerCase())
  if (!byID && named.length > 1)
    return { problem: `Agent name "${name}" matches more than one agent: ${named.map((agent) => agent.id).join(", ")}. Pass the id with --agent.` }
  const entry = byID ?? named[0]
  if (!entry) return { problem: `Agent not found: "${name}".${available}${hint}` }
  if (entry.mode === "subagent")
    return { problem: `Only other agents can start this subagent: "${name}".${available}${hint}` }
  return { entry }
}

/** Why `run --agent <name>` cannot start, or undefined when it can. */
export function agentProblem(name: string, agents: readonly AgentEntry[]): string | undefined {
  const found = matchAgent(name, agents)
  return "problem" in found ? found.problem : undefined
}

/** The id the server knows the agent by. Throws with the reason when the name cannot start a session. */
export function agentID(name: string, agents: readonly AgentEntry[]): string {
  const found = matchAgent(name, agents)
  if ("problem" in found) throw new Error(found.problem)
  return found.entry.id
}

/** Looks up the agent named in `directory` and returns its id, or throws with the reason. */
export async function resolveRunAgent(client: YukiOshiClient, directory: string, name: string) {
  await Effect.runPromise(waitForPlugins(client, directory))
  const response = await client.agent.list({ location: { directory } })
  return agentID(name, response.data)
}
