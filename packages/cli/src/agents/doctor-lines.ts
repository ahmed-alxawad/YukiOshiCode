// The doctor lines about the agent backend. Pure: the caller passes the embedded copy (or null) in, so the
// check neither starts nor reads the backend.

import type { EmbeddedProgram, VmOptions } from "@yukioshi/agents"
import type { DoctorCheck } from "../doctor"

export function backendChecks(embedded: EmbeddedProgram | null, vm?: ProtectionInput): DoctorCheck[] {
  if (!embedded) {
    return [{ name: "background agents", status: "skipped", detail: "not in this build (built with --skip-agentd or run from source)" }]
  }
  return [{ name: "background agents", status: "ok", detail: `version ${embedded.version}` }, protectionCheck(vm)]
}

/** The user's container setting, and where its engine was found in PATH (null when it is not). */
export interface ProtectionInput {
  readonly vm: VmOptions | undefined
  readonly enginePath: string | null
}

/**
 * Which protection the jobs run with. The image is not checked here: that would mean running the engine, and the
 * backend checks it when a job starts and refuses that job with its own next step. Nothing falls back silently.
 */
export function protectionCheck(input: ProtectionInput | undefined): DoctorCheck {
  const vm = input?.vm
  if (vm === undefined || vm.engine === "off") {
    return { name: "job protection", status: "ok", detail: "sandbox only: jobs run in the OS sandbox, no container (background_agents.vm is off)" }
  }
  if (input?.enginePath === null) {
    return {
      name: "job protection",
      status: "problem",
      detail: `${vm.engine} is not installed or not in PATH, so no job can start in it: install ${vm.engine}, or set background_agents.vm.engine to off`,
    }
  }
  return {
    name: "job protection",
    status: "ok",
    detail: `${vm.engine} with image ${vm.image ?? "(none)"}: jobs run in the container; the image is not checked here and is never pulled by YukiOshi`,
  }
}

/**
 * What the nesting probe found, in words for the user. `single` is one bubblewrap level, `nested` is a bubblewrap
 * inside another. When only the nested level fails, the agent's own sandbox cannot start inside YukiOshi's sandbox,
 * so its background jobs are protected by YukiOshi's sandbox alone.
 */
export function nestingCheck(probe: { bwrap: boolean; single: boolean; nested: boolean }): DoctorCheck {
  const name = "agent sandbox nesting"
  if (!probe.bwrap) return { name, status: "skipped", detail: "bubblewrap (bwrap) not found; nesting not checked" }
  if (!probe.single) return { name, status: "skipped", detail: "bubblewrap does not start here; nesting not checked" }
  if (probe.nested) return { name, status: "ok", detail: "an agent's own sandbox can start inside YukiOshi's sandbox" }
  return {
    name,
    // Not a fault of the installation: the jobs run, with one sandbox instead of two, and the row says so.
    status: "ok",
    detail:
      "an agent's own sandbox cannot start inside YukiOshi's sandbox here, so background jobs of Claude Code and Codex are protected only by YukiOshi's sandbox (or are refused when background_agents.require_agent_sandbox is set)",
  }
}
