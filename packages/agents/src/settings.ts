// The backend's safety settings as hello reports them and settings.apply takes them. This file is the one place that
// decides when two sets of settings are the same, which change is stricter, and which notice a change gives, so that
// every client (the TUI, the cli, the core service) agrees.
import type { ConnectOptions } from "./api"

/** The backend's default when the user sets no job limit: the engine's MAX_RUNNING. Sandbox on is its default too. */
export const DEFAULT_MAX_RUNNING = 8

/** JSON-RPC codes of the backend that a client must tell apart. */
export const RPC_NOT_ALLOWED = -32002
export const RPC_METHOD_NOT_FOUND = -32601
export const RPC_INVALID_PARAMS = -32602

/** The six values of hello and settings.apply: the names of agents are the backend's, the values are the user's. */
export interface SafetyWire {
  agent_sandbox: "on" | "off"
  allow_hosts: string[]
  env_keep: Record<string, string[]>
  programs: Record<string, string>
  max_running: number
  require_agent_sandbox: boolean
}

/**
 * What a connection tells its user about a change. Each is one sentence's worth of meaning; the text is the client's.
 * `stricter`: the change took effect now, and running sessions were closed (`terminals`: an open terminal keeps the old
 * sandbox, or the old hosts until its next relay connection, so it must be closed to use the new settings).
 * `next_session`: a looser or not comparable change, which counts from the next session.
 * `keep_running`: not applied by settings.apply; it counts once the backend restarts.
 * `refused`: the backend took none of the values; `message` is its reason.
 */
export type SettingsNotice =
  | { readonly kind: "stricter"; readonly terminals: boolean }
  | { readonly kind: "next_session" }
  | { readonly kind: "keep_running"; readonly on: boolean }
  | { readonly kind: "refused"; readonly message: string }

/** Whether the caller gave any setting. Without one, the connection leaves the backend's settings as they are. */
export function hasSettings(options: ConnectOptions): boolean {
  return (
    options.keepRunning !== undefined ||
    options.maxRunning !== undefined ||
    options.programs !== undefined ||
    options.allowHosts !== undefined ||
    options.sandbox !== undefined ||
    options.envKeep !== undefined ||
    options.requireAgentSandbox !== undefined
  )
}

/**
 * The six values for these options. A setting the caller leaves out gets the backend's own default, so that it is
 * compared and sent like any other value.
 */
export function safetyOf(options: ConnectOptions): SafetyWire {
  return normalized({
    agent_sandbox: options.sandbox === false ? "off" : "on",
    allow_hosts: options.allowHosts ?? [],
    env_keep: options.envKeep ?? {},
    programs: options.programs ?? {},
    max_running: options.maxRunning ?? DEFAULT_MAX_RUNNING,
    require_agent_sandbox: options.requireAgentSandbox === true,
  })
}

/**
 * The values of a hello answer, or undefined when it has not all of the first five: an older backend, which has no
 * settings to compare. A backend that does not report `require_agent_sandbox` does not demand it.
 */
export function safetyOfHello(answer: Record<string, unknown>): SafetyWire | undefined {
  const { agent_sandbox: sandbox, allow_hosts: hosts, env_keep: envKeep, programs, max_running: maxRunning } = answer
  if (sandbox !== "on" && sandbox !== "off") return undefined
  if (!Array.isArray(hosts) || !isRecord(envKeep) || !isRecord(programs) || typeof maxRunning !== "number") return undefined
  return normalized({
    agent_sandbox: sandbox,
    allow_hosts: hosts as string[],
    env_keep: envKeep as Record<string, string[]>,
    programs: programs as Record<string, string>,
    max_running: maxRunning,
    require_agent_sandbox: answer["require_agent_sandbox"] === true,
  })
}

/**
 * Host names are compared in lower case and without order or repeats; a name list without names is the same as none; keys are
 * sorted, so that two sets of the same settings are equal as JSON.
 */
function normalized(input: {
  agent_sandbox: "on" | "off"
  allow_hosts: readonly string[]
  env_keep: Partial<Record<string, readonly string[] | undefined>>
  programs: Partial<Record<string, string | undefined>>
  max_running: number
  require_agent_sandbox: boolean
}): SafetyWire {
  const allowHosts = [...new Set(input.allow_hosts.map((host) => host.trim().toLowerCase()))].sort()
  const envKeep: Record<string, string[]> = {}
  for (const agent of Object.keys(input.env_keep).sort()) {
    const names = input.env_keep[agent]
    if (names && names.length > 0) envKeep[agent] = [...new Set(names)].sort()
  }
  const programs: Record<string, string> = {}
  for (const agent of Object.keys(input.programs).sort()) {
    const program = input.programs[agent]
    if (program !== undefined) programs[agent] = program
  }
  return {
    agent_sandbox: input.agent_sandbox,
    allow_hosts: allowHosts,
    env_keep: envKeep,
    programs,
    max_running: input.max_running,
    require_agent_sandbox: input.require_agent_sandbox,
  }
}

export function sameSafety(a: SafetyWire, b: SafetyWire): boolean {
  return JSON.stringify(a) === JSON.stringify(b)
}

/**
 * The notices for a change from `before` to `after` (the backend's and the user's). Stricter: the sandbox turned on, the agent
 * sandbox demanded, a host or a kept name was dropped (the backend closes running sessions for these, as its engine does). Looser or not
 * comparable: the sandbox turned off, a host or name added, a program or the job limit changed; these count from the
 * next session. A change can give both.
 */
export function noticesOf(before: SafetyWire, after: SafetyWire): SettingsNotice[] {
  const sandboxOn = before.agent_sandbox === "off" && after.agent_sandbox === "on"
  const sandboxOff = before.agent_sandbox === "on" && after.agent_sandbox === "off"
  const hostsDropped = before.allow_hosts.some((host) => !after.allow_hosts.includes(host))
  const hostsAdded = after.allow_hosts.some((host) => !before.allow_hosts.includes(host))
  const namesDropped = namesMissing(before.env_keep, after.env_keep)
  const namesAdded = namesMissing(after.env_keep, before.env_keep)
  const programsChanged = JSON.stringify(before.programs) !== JSON.stringify(after.programs)
  const limitChanged = before.max_running !== after.max_running
  const bothDemanded = !before.require_agent_sandbox && after.require_agent_sandbox
  const bothDropped = before.require_agent_sandbox && !after.require_agent_sandbox

  const notices: SettingsNotice[] = []
  if (sandboxOn || bothDemanded || hostsDropped || namesDropped) notices.push({ kind: "stricter", terminals: sandboxOn || hostsDropped })
  if (sandboxOff || bothDropped || hostsAdded || namesAdded || programsChanged || limitChanged) notices.push({ kind: "next_session" })
  return notices
}

/** Whether `of` has a name that `in_` does not have for the same agent. */
function namesMissing(of: Record<string, string[]>, in_: Record<string, string[]>): boolean {
  return Object.entries(of).some(([agent, names]) => names.some((name) => !(in_[agent] ?? []).includes(name)))
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}
