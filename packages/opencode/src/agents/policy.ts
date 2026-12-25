import { Wildcard } from "@yukioshi/core/util/wildcard"
import type { Mode } from "@/permission"
import type { Access, Action, Effect, Policy, PolicyRule } from "@yukioshi/agents"

/** One YukiOshi permission rule, as the permission service stores it. The last match wins there. */
export interface RuleInput {
  readonly permission: string
  readonly pattern: string
  readonly action: "allow" | "deny" | "ask"
}

type Named = Exclude<Action, "tool">

// The permission names of each action. The first one is the action itself. The others are aliases:
// they may deny or ask, but an alias never widens what its action allows.
const NAMES: Record<Named, { readonly name: string; readonly aliases: readonly string[] }> = {
  command: { name: "bash", aliases: [] },
  edit: { name: "edit", aliases: ["write", "apply_patch"] },
  read: { name: "read", aliases: [] },
  network: { name: "webfetch", aliases: ["websearch"] },
}
const NAMED: readonly Named[] = ["command", "edit", "read", "network"]

// `?` matches one character in YukiOshi and is read literally by the backend, and `\` is a path
// separator here only. A deny or ask is widened to what it meant; an allow cannot be, so it asks.
const UNCERTAIN = /[?\\]/
const NO_NESTED_JOBS: PolicyRule = { action: "tool", pattern: "agents", effect: "deny" }

function matches(permission: string, key: string) {
  return Wildcard.match(permission, key)
}

function widen(pattern: string) {
  return pattern.replaceAll("?", "*").replaceAll("\\", "/")
}

/**
 * Effect of one rule for one action. Strict on purpose: an allow becomes "ask" when it is an alias,
 * when the mode wants a person, when the backend could read it differently, when it is a tool the
 * backend does not know, or when a command could stretch over more than it names. Plan mode refuses
 * every action except reads, as the permission service does.
 */
function effectFor(rule: RuleInput, action: Action, mode: Mode, primary: boolean): Effect {
  if (mode === "plan" && action !== "read") return "deny"
  if (rule.action === "deny") return "deny"
  if (rule.action === "ask") return "ask"
  if (!primary || mode === "review" || action === "tool") return "ask"
  if (UNCERTAIN.test(rule.pattern)) return "ask"
  if (action === "command" && rule.pattern.includes("*")) return "ask"
  return "allow"
}

function rulesFor(rule: RuleInput, action: Action, mode: Mode, primary: boolean): PolicyRule[] {
  const effect = effectFor(rule, action, mode, primary)
  const pattern = effect === "allow" ? rule.pattern : widen(rule.pattern)
  // The backend matches "git *" only where a command has an argument. YukiOshi also matches the bare command.
  const bare = action === "command" && pattern.endsWith(" *") && effect !== "allow"
  const base = { action, effect }
  return bare ? [{ ...base, pattern }, { ...base, pattern: pattern.slice(0, -2) }] : [{ ...base, pattern }]
}

// A tool is named by its permission. Its arguments are not visible to the backend, so only a rule
// for every argument ("*") can be written; any narrower rule asks.
function toolRulesFor(rule: RuleInput, mode: Mode): PolicyRule[] {
  const effect = effectFor(rule, "tool", mode, false)
  const narrow = rule.pattern !== "*" && effect !== "deny"
  return [{ action: "tool", pattern: rule.permission, effect: narrow ? "ask" : effect }]
}

function expand(rule: RuleInput, mode: Mode): PolicyRule[] {
  const named = NAMED.flatMap((action) => {
    const names = NAMES[action]
    if (matches(names.name, rule.permission)) return rulesFor(rule, action, mode, true)
    if (names.aliases.some((alias) => matches(alias, rule.permission))) return rulesFor(rule, action, mode, false)
    return []
  })
  return [...named, ...toolRulesFor(rule, mode)]
}

function lastRule(rules: readonly RuleInput[], permission: string, pattern: string) {
  return rules.findLast((rule) => matches(permission, rule.permission) && rule.pattern === pattern)
}

function accessFor(rules: readonly RuleInput[], mode: Mode): Access {
  if (mode === "plan") return "read_only"
  return lastRule(rules, "edit", "*")?.action === "deny" ? "read_only" : "project"
}

// The network is open only when every rule about web access allows every address.
function networkFor(rules: readonly RuleInput[], mode: Mode) {
  if (mode === "plan" || mode === "review") return false
  const web = rules.filter((rule) => matches("webfetch", rule.permission) || matches("websearch", rule.permission))
  return web.length > 0 && web.every((rule) => rule.action === "allow" && rule.pattern === "*")
}

/**
 * The policy of a job, from the permission rules and mode of the session that starts it. The backend
 * checks the rules in order and any deny wins, so the YukiOshi rules are reversed and written out per
 * action. Anything that cannot be written exactly becomes an ask, never an allow.
 */
export function policyFor(rules: readonly RuleInput[], mode: Mode): Policy {
  const mapped = [...rules].reverse().flatMap((rule) => expand(rule, mode))
  return {
    access: accessFor(rules, mode),
    network: networkFor(rules, mode),
    rules: [NO_NESTED_JOBS, ...mapped],
  }
}
