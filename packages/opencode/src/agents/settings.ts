import type { ConfigAgentsV1 } from "@yukioshi/core/v1/config/agents"
import type { AgentKind } from "@yukioshi/agents"

export interface AgentsSettings {
  readonly enabled: boolean
  readonly reservePercent: number
  readonly keepRunning: boolean
  readonly maxRunning: number
  readonly limits: { readonly minutes: number; readonly turns: number; readonly costUsd: number | null }
  readonly programs: Partial<Record<AgentKind, string>>
}

type Failed = { readonly ok: false; readonly message: string }
export type Parsed = { readonly ok: true; readonly value: AgentsSettings } | Failed

const KINDS: readonly AgentKind[] = ["claude", "codex", "antigravity", "opencode"]
const DEFAULT_RESERVE = 10
const DEFAULT_MAX_RUNNING = 8
const DEFAULT_MINUTES = 60
const DEFAULT_TURNS = 50

function invalid(message: string): Failed {
  return { ok: false, message: `agents: ${message}. Fix the \`agents\` setting in the configuration.` }
}

function positive(value: number | undefined, fallback: number) {
  return value === undefined ? fallback : value
}

type Programs = Partial<Record<AgentKind, string>>

function programsOf(input: Record<string, string> | undefined): Failed | { readonly ok: true; readonly value: Programs } {
  const programs: Programs = {}
  for (const [name, program] of Object.entries(input ?? {})) {
    if (!KINDS.includes(name as AgentKind)) return invalid(`unknown agent "${name}" in programs`)
    if (program.trim() === "") return invalid(`programs.${name} is empty`)
    programs[name as AgentKind] = program
  }
  return { ok: true, value: programs }
}

/**
 * The agents settings with their defaults. A value out of range is an error with a sentence for the
 * user, never a silent fallback: a wrong limit should be seen, not guessed around.
 */
export function parseSettings(input: ConfigAgentsV1.Info | undefined): Parsed {
  const reserve = positive(input?.reserve_percent, DEFAULT_RESERVE)
  if (!Number.isFinite(reserve) || reserve < 0 || reserve > 100) return invalid("reserve_percent must be between 0 and 100")
  const maxRunning = positive(input?.limits?.max_running, DEFAULT_MAX_RUNNING)
  if (!Number.isInteger(maxRunning) || maxRunning < 1) return invalid("limits.max_running must be a whole number of 1 or more")
  const minutes = positive(input?.limits?.minutes, DEFAULT_MINUTES)
  if (!(minutes > 0)) return invalid("limits.minutes must be more than 0")
  const turns = positive(input?.limits?.turns, DEFAULT_TURNS)
  if (!Number.isInteger(turns) || turns < 1) return invalid("limits.turns must be a whole number of 1 or more")
  const costUsd = input?.limits?.cost_usd ?? null
  if (costUsd !== null && !(costUsd > 0)) return invalid("limits.cost_usd must be more than 0")
  const programs = programsOf(input?.programs)
  if (!programs.ok) return programs
  return {
    ok: true,
    value: {
      enabled: input?.enabled !== false,
      reservePercent: reserve,
      keepRunning: input?.keep_running === true,
      maxRunning,
      limits: { minutes, turns, costUsd },
      programs: programs.value,
    },
  }
}
