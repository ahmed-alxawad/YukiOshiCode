import { connect, type AgentsClient, type ConnectOptions, type EmbeddedProgram } from "@yukioshi/agents"
import { Context } from "effect"
import type { Settings } from "./interface.js"

/**
 * Which agent backend program this build runs: the one named explicitly (for tests and development), else the copy the
 * build embeds (null when the build has none). The program that set it, the cli, also gives the data folder.
 * Undefined means no program was set, so the feature is not available.
 */
export interface Program {
  readonly explicit?: string
  readonly embedded: EmbeddedProgram | null
  readonly dataDir: string
}

/** Set by the program's layer. Read by the background agents service; its default is "not set". */
export const Program = Context.Reference<Program | undefined>("@yukioshi/BackgroundAgents/Program", {
  defaultValue: () => undefined,
})

/**
 * The backend settings of `background_agents` that a connection passes on (the programs per agent, how many run), and
 * what the client does with the changes a running backend reports (onSettings).
 */
export type BackendOptions = Pick<ConnectOptions, "keepRunning" | "maxRunning" | "programs" | "allowHosts" | "sandbox" | "envKeep" | "vm" | "requireAgentSandbox" | "onSettings">

/** The backend settings of a user, every field set: what backendOptionsOf answers. */
export type BackendSettings = Pick<Settings, "keepRunning" | "maxRunning" | "programs" | "allowHosts" | "sandbox" | "envKeep" | "vm" | "requireAgentSandbox">

/**
 * The one place that turns the user's `background_agents` settings into the backend options. Every way of starting
 * or connecting to the backend (the TUI, the server, the cli) goes through it, so they all pass the same settings.
 */
export function backendOptionsOf(settings: Settings): BackendSettings {
  return {
    keepRunning: settings.keepRunning,
    maxRunning: settings.maxRunning,
    programs: settings.programs,
    allowHosts: settings.allowHosts,
    sandbox: settings.sandbox,
    envKeep: settings.envKeep,
    vm: settings.vm,
    requireAgentSandbox: settings.requireAgentSandbox,
  }
}

/**
 * The backend fields as the server's settings route answers them: plain JSON objects and arrays. Built only from
 * backendOptionsOf, so the route and the TUI that reads it cannot drop a field on the way.
 */
export type BackendWire = Omit<BackendSettings, "envKeep" | "programs" | "allowHosts"> & {
  readonly envKeep: Record<string, string[]>
  readonly programs: Record<string, string>
  readonly allowHosts: string[]
}

export function backendWireOf(settings: Settings): BackendWire {
  const options = backendOptionsOf(settings)
  return {
    ...options,
    // Empty entries are left out: JSON has no undefined.
    envKeep: Object.fromEntries(
      Object.entries(options.envKeep).filter((entry): entry is [string, string[]] => entry[1] !== undefined).map(([agent, names]) => [agent, [...names]]),
    ),
    programs: Object.fromEntries(
      Object.entries(options.programs).filter((entry): entry is [string, string] => entry[1] !== undefined),
    ),
    allowHosts: [...options.allowHosts],
    vm: { ...options.vm },
  }
}

/** The first protection setting of the answer that is missing or cannot be read: without it the jobs would run looser. */
function unreadProtection(wire: Partial<Record<keyof BackendWire, unknown>>): string | undefined {
  const object = (value: unknown): value is Record<string, unknown> =>
    typeof value === "object" && value !== null && !Array.isArray(value)
  if (typeof wire.sandbox !== "boolean") return "sandbox"
  if (typeof wire.requireAgentSandbox !== "boolean") return "require_agent_sandbox"
  if (!Array.isArray(wire.allowHosts)) return "allow_hosts"
  if (!object(wire.envKeep)) return "env_keep"
  const vm = wire.vm
  if (!object(vm)) return "vm"
  if (vm.engine === "off") return undefined
  if ((vm.engine !== "docker" && vm.engine !== "podman") || typeof vm.image !== "string" || vm.image.trim() === "") return "vm"
  return undefined
}

/** The inverse of backendWireOf: what a client that read the route passes on to connect. */
export function backendOptionsOfWire(wire: BackendWire): BackendOptions {
  const unread = unreadProtection(wire)
  if (unread !== undefined) {
    throw new Error(
      `The server did not say how agent jobs are protected (background_agents.${unread}), so the agent backend is not ` +
        "started. Restart or update the YukiOshi Code server.",
    )
  }
  return {
    ...wire,
    envKeep: wire.envKeep as BackendOptions["envKeep"],
    programs: wire.programs as BackendOptions["programs"],
  }
}

/**
 * Connects to the backend. Started on first use: `startIfMissing` starts it only when no backend runs yet, so a
 * backend that is never asked for is never started. The secret of the backend never leaves this process.
 */
export function openBackend(program: Program, signal?: AbortSignal, options: BackendOptions = {}): Promise<AgentsClient> {
  return connect({
    dataDir: program.dataDir,
    program: program.explicit,
    embedded: program.embedded,
    startIfMissing: true,
    signal,
    ...options,
  })
}

/**
 * Connects only to a backend that already runs, for the job events a listener asks for: a listener never starts one.
 * Rejects when none runs.
 */
export function openRunningBackend(
  program: Program,
  signal?: AbortSignal,
  options: BackendOptions = {},
): Promise<AgentsClient> {
  return connect({
    dataDir: program.dataDir,
    program: program.explicit,
    embedded: program.embedded,
    startIfMissing: false,
    signal,
    ...options,
  })
}

/** Whether a backend program can run: named explicitly, or embedded in this build. */
export const programAvailable = (program: Program | undefined): boolean =>
  program !== undefined && (program.explicit !== undefined || program.embedded !== null)
