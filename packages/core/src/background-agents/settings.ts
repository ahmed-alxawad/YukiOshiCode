import type { ConfigBackgroundAgents } from "@yukioshi/schema/config/background-agents"
import type { AgentKind, Network } from "@yukioshi/agents/types"
import type { VmOptions } from "@yukioshi/agents"
import type { Settings } from "./interface.js"

export type Parsed = { readonly ok: true; readonly value: Settings } | { readonly ok: false; readonly message: string }

const KINDS: readonly AgentKind[] = ["claude", "codex", "antigravity", "opencode"]
const ENGINES: readonly VmOptions["engine"][] = ["off", "docker", "podman"]
const DEFAULT_RESERVE = 10
const DEFAULT_MAX_RUNNING = 8
const DEFAULT_MINUTES = 60
const DEFAULT_TURNS = 50
const DEFAULT_NETWORK: Network = "service"
const NETWORK_RANK: Record<Network, number> = { off: 0, service: 1, full: 2 }
// The same names the backend takes for `--allow-host`: labels of letters, digits and dashes, an optional leading dot.
const HOST_NAME = /^\.?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$/

const invalid = (message: string): Parsed => ({
  ok: false,
  message: `background_agents: ${message}. Fix the \`background_agents\` setting in the configuration.`,
})

/**
 * The background agents settings with their defaults. A value out of range is an error with a sentence for the user,
 * never a silent fallback: a wrong limit should be seen, not guessed around.
 */
export function parseSettings(input: ConfigBackgroundAgents.Info | undefined): Parsed {
  const reserve = input?.reserve_percent ?? DEFAULT_RESERVE
  if (!Number.isFinite(reserve) || reserve < 0 || reserve > 100) return invalid("reserve_percent must be between 0 and 100")
  const maxRunning = input?.limits?.max_running ?? DEFAULT_MAX_RUNNING
  if (!Number.isInteger(maxRunning) || maxRunning < 1) return invalid("limits.max_running must be a whole number of 1 or more")
  const minutes = input?.limits?.minutes ?? DEFAULT_MINUTES
  if (!(minutes > 0)) return invalid("limits.minutes must be more than 0")
  const turns = input?.limits?.turns ?? DEFAULT_TURNS
  if (!Number.isInteger(turns) || turns < 1) return invalid("limits.turns must be a whole number of 1 or more")
  const costUsd = input?.limits?.cost_usd ?? null
  if (costUsd !== null && !(costUsd > 0)) return invalid("limits.cost_usd must be more than 0")

  // The container protection is all or nothing: an engine with its image, or off. A half setting is an error, never a
  // job that runs without the protection the user asked for.
  const vm = input?.vm
  if (vm !== undefined && !ENGINES.includes(vm.engine)) return invalid(`vm.engine must be off, docker or podman`)
  const vmImage = vm?.image?.trim()
  if (vm !== undefined && vm.engine !== "off" && (vmImage === undefined || vmImage === "")) {
    return invalid(`vm.engine is ${vm.engine}, but vm.image is not set: set the image you built, or set vm.engine to off`)
  }
  if (vm !== undefined && vm.engine === "off" && vm.image !== undefined) {
    return invalid("vm.image is set, but vm.engine is off: set vm.engine to docker or podman, or remove vm.image")
  }

  const allowHosts: string[] = []
  for (const raw of input?.allow_hosts ?? []) {
    const host = raw.trim().toLowerCase()
    if (!HOST_NAME.test(host)) return invalid(`allow_hosts has ${JSON.stringify(raw)}, which is not a host name`)
    if (!allowHosts.includes(host)) allowHosts.push(host)
  }

  const programs: Partial<Record<AgentKind, string>> = {}
  for (const [name, program] of Object.entries(input?.programs ?? {})) {
    if (!KINDS.includes(name as AgentKind)) return invalid(`unknown agent "${name}" in programs`)
    if (program.trim() === "") return invalid(`programs.${name} is empty`)
    programs[name as AgentKind] = program
  }
  const envKeep: Partial<Record<AgentKind, readonly string[]>> = {}
  for (const [name, variables] of Object.entries(input?.env_keep ?? {})) {
    if (!KINDS.includes(name as AgentKind)) return invalid(`unknown agent "${name}" in env_keep`)
    envKeep[name as AgentKind] = variables
  }

  return {
    ok: true,
    value: {
      enabled: input?.enabled !== false,
      reservePercent: reserve,
      keepRunning: input?.keep_running === true,
      jobTools: input?.job_tools,
      // The sandbox is on unless the user turns it off: a project cannot change it (see the untrusted rules).
      sandbox: input?.sandbox !== false,
      requireAgentSandbox: input?.require_agent_sandbox === true,
      // Off unless the user sets an engine. A project cannot set it (the untrusted rules drop it).
      vm: vm === undefined || vm.engine === "off" ? { engine: "off" } : { engine: vm.engine, image: vmImage },
      network: input?.network ?? DEFAULT_NETWORK,
      allowHosts,
      envKeep,
      maxRunning,
      limits: { minutes, turns, costUsd },
      programs,
    },
  }
}

/** The narrower of two network levels: off is narrower than service, service narrower than full. */
export function narrowerOf(a: Network, b: Network): Network {
  return NETWORK_RANK[a] <= NETWORK_RANK[b] ? a : b
}

/** Whether a job gets the job tools: the user's setting if there is one, otherwise only in a trusted project. */
export function jobToolsOn(setting: boolean | undefined, trusted: boolean): boolean {
  return setting ?? trusted
}
