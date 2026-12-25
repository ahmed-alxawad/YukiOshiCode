import { Wildcard } from "@yukioshi/core/util/wildcard"
import type { Mode } from "@/permission"
import type { Access, Action, Effect, Policy, PolicyRule } from "@yukioshi/agents"

/** One YukiOshi permission rule, as the permission service stores it. The last match wins there. */
export interface RuleInput {
  readonly permission: string
  readonly pattern: string
  readonly action: "allow" | "deny" | "ask"
}

const ACTIONS: readonly Action[] = ["command", "edit", "read", "network", "tool"]
const ACTION_OF: Record<string, Action> = {
  bash: "command",
  edit: "edit",
  write: "edit",
  apply_patch: "edit",
  read: "read",
  webfetch: "network",
  websearch: "network",
}
// The backend matches patterns literally except for `*`. Anything else could match differently over
// there, so such a rule may only ask, never allow or deny.
const UNSUPPORTED = /[?[\]{}\\!()|^$]/
const WILDCARD = /[*?]/
// The job must never start other jobs, whatever the rules say.
const NO_NESTED_JOBS: PolicyRule = { action: "tool", pattern: "agents", effect: "deny" }

// A rule keyed by "*" covers every kind of action, so it is written out once per action.
function actionsOf(permission: string): readonly Action[] {
  if (WILDCARD.test(permission)) return ACTIONS
  return [ACTION_OF[permission] ?? "tool"]
}

/**
 * Effect of one rule for one action. Strict on purpose: an allow becomes "ask" when the backend
 * could widen it (a command with `*` is one line there but split into subcommands here), when it
 * is a tool the backend does not know, or when the mode wants a person. Plan mode refuses every
 * action except reads, as the permission service does.
 */
function effectFor(rule: RuleInput, action: Action, mode: Mode): Effect {
  if (mode === "plan" && action !== "read") return "deny"
  const literal = !UNSUPPORTED.test(rule.pattern)
  if (rule.action === "deny") return literal ? "deny" : "ask"
  if (rule.action === "ask" || !literal) return "ask"
  if (mode === "review" || action === "tool") return "ask"
  if (action === "command" && rule.pattern.includes("*")) return "ask"
  return "allow"
}

function lastRule(rules: readonly RuleInput[], permission: string, pattern: string) {
  return rules.findLast((rule) => Wildcard.match(permission, rule.permission) && rule.pattern === pattern)
}

function accessFor(rules: readonly RuleInput[], mode: Mode): Access {
  if (mode === "plan") return "read_only"
  return lastRule(rules, "edit", "*")?.action === "deny" ? "read_only" : "project"
}

function networkFor(rules: readonly RuleInput[], mode: Mode) {
  if (mode === "plan" || mode === "review") return false
  return lastRule(rules, "webfetch", "*")?.action === "allow"
}

/**
 * The policy of a job, from the permission rules and mode of the session that starts it. The
 * backend checks rules in order and the first match decides, so the YukiOshi rules are reversed.
 */
export function policyFor(rules: readonly RuleInput[], mode: Mode): Policy {
  const mapped = [...rules].reverse().flatMap((rule) =>
    actionsOf(rule.permission).map((action) => ({
      action,
      pattern: rule.pattern,
      effect: effectFor(rule, action, mode),
    })),
  )
  return {
    access: accessFor(rules, mode),
    network: networkFor(rules, mode),
    rules: [...mapped, NO_NESTED_JOBS],
  }
}
