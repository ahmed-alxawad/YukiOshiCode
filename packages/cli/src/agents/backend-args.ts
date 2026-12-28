// Turns the user's `background_agents` settings into the command line of the agent backend, and builds the
// `service` calls that the backend program itself answers. Nothing here decides anything about jobs: the
// backend (crates/agentd) owns the service, the queue and the sandbox; this module only passes them on.

import { backendArguments } from "@yukioshi/agents/start"
import type { EmbeddedProgram } from "@yukioshi/agents"
import { backendOptionsOf } from "@yukioshi/core/background-agents/backend"
import type { Settings } from "@yukioshi/core/background-agents/interface"

export type ServiceAction = "install" | "remove" | "status"

/** The flags of `yukioshi-agentd` for these settings. The backend fixes them when it starts. */
export function backendFlags(settings: Settings, dataDir: string, keepRunning = settings.keepRunning): string[] {
  // The same options every other way of starting the backend passes (backendOptionsOf); the flags only spell them.
  return backendArguments({ dataDir, ...backendOptionsOf(settings), keepRunning })
}

/** `service install --data-dir <folder>`, `service remove` or `service status`, as the backend program reads them. */
export function serviceArguments(action: ServiceAction, dataDir: string): string[] {
  return action === "install" ? ["service", "install", "--data-dir", dataDir] : ["service", action]
}

export interface ServiceResult {
  readonly code: number
  readonly output: string
}

/**
 * Runs one `service` call of the backend program and returns what it printed. The program decides and
 * answers; a failure is its message, passed on as it is.
 */
export async function runServiceAction(
  program: string,
  action: ServiceAction,
  dataDir: string,
  run: (program: string, args: string[]) => Promise<ServiceResult>,
): Promise<string> {
  const result = await run(program, serviceArguments(action, dataDir))
  if (result.code !== 0) throw new Error(result.output.trim() || `Could not ${action} the background service (exit ${result.code}). Run \`yukioshi jobs service status\` to check it.`)
  return result.output.trimEnd()
}

/**
 * The backend program to run: the one named in the environment (for tests and development), else the copy
 * built into this program, installed in the data folder. A build without one stops with a message.
 */
export async function backendProgram(input: {
  readonly explicit?: string | undefined
  readonly embedded: EmbeddedProgram | null
  readonly dataDir: string
  readonly install: (embedded: EmbeddedProgram, dataDir: string) => Promise<string>
}): Promise<string> {
  if (input.explicit) return input.explicit
  if (!input.embedded) throw new Error("Background agents are not included in this build. Install an official YukiOshi Code release to use them.")
  return input.install(input.embedded, input.dataDir)
}
