import type { Network, Policy } from "@yukioshi/agents/types"
import type { Mode } from "../permission/mode.js"
import type { Settings } from "./interface.js"
import { policyFor, type RuleInput } from "./policy.js"
import { narrowerOf } from "./settings.js"

/** The setup a `%` prompt in the TUI gets from the server: whether agents may start, and the policy they would get. */
export interface JobSetup {
  readonly enabled: boolean
  /** Why agents may not start, when `enabled` is false: the feature is off, no backend, or the project is untrusted. */
  readonly blocked?: "off" | "no-backend" | "untrusted"
  readonly reservePercent: number
  readonly limits: { readonly minutes: number; readonly turns: number; readonly costUsd: number | null }
  readonly policy: Policy
}

/** A permission rule of the agent, as the permission service stores it. */
export interface Rule {
  readonly action: string
  readonly resource: string
  readonly effect: "allow" | "deny" | "ask"
}

/**
 * The policy a job of this session gets: the agent's rules under the session's mode, never looser than the mode.
 * Plan mode leaves only reads.
 */
export function policyOf(rules: readonly Rule[], mode: Mode, network: Network): Policy {
  const inputs: RuleInput[] = rules.map((rule) => ({ permission: rule.action, pattern: rule.resource, action: rule.effect }))
  return policyFor(inputs, mode, network)
}

/**
 * The network of one job: the level it names, else the setting. The user names any level (`byUser`). Anyone else, the
 * model's tool, can only narrow the setting: it never gets more network than the user allowed.
 */
export function networkOf(settings: Settings, requested: Network | undefined, byUser: boolean): Network {
  if (requested === undefined) return settings.network
  return byUser ? requested : narrowerOf(requested, settings.network)
}

/**
 * Setup for one job of the session. Disabled unless the feature is on, the backend program exists and the project is
 * trusted: a `%` prompt in an untrusted project goes to the model as ordinary text.
 */
export function jobSetup(input: {
  readonly settings: Settings
  readonly available: boolean
  readonly trusted: boolean
  readonly mode: Mode
  readonly rules: readonly Rule[]
}): JobSetup {
  const blocked = !input.settings.enabled ? "off" : !input.available ? "no-backend" : !input.trusted ? "untrusted" : undefined
  return {
    enabled: blocked === undefined,
    ...(blocked === undefined ? {} : { blocked }),
    reservePercent: input.settings.reservePercent,
    limits: input.settings.limits,
    policy: policyOf(input.rules, input.mode, input.settings.network),
  }
}
