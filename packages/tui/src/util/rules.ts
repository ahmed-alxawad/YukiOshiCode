import type { PermissionRule } from "@yukioshi/client"
import { plain } from "@yukioshi/core/background-agents/format"
import { PERMISSION as BROWSER_CONTROL } from "@yukioshi/schema/config/browser-control"

export type RuleSource = { label: string; rules: ReadonlyArray<PermissionRule> }

/**
 * One rule in plain words, e.g. `shell: ask before commands starting with rm`. A deny rule is marked DENY so it
 * stands out. Text from config is made plain before it reaches the terminal.
 */
export function ruleSentence(rule: PermissionRule): string {
  const action = rule.action === BROWSER_CONTROL ? "browser" : plain(rule.action)
  const target = ruleTarget(rule.action, plain(rule.resource))
  if (rule.effect === "deny") return `${action}: DENY ${target}`
  if (rule.effect === "ask") return `${action}: ask before ${target}`
  return `${action}: allow ${target}`
}

function ruleTarget(action: string, resource: string): string {
  if (resource === "*") return action === "shell" ? "any command" : "anything"
  if (action === BROWSER_CONTROL) return browserRuleTarget(resource)
  if (action !== "shell") return resource
  if (resource.endsWith(" *")) return `commands starting with ${resource.slice(0, -2)}`
  return `the command ${resource}`
}

/** A browser control rule's resource in plain words: `open:example.com:443` reads as "opening example.com". */
function browserRuleTarget(resource: string): string {
  if (resource.startsWith("open:")) return `opening ${resource.slice("open:".length).replace(/:443$/, "")}`
  if (resource.startsWith("sign-in:")) return `signing in on ${resource.slice("sign-in:".length)}`
  if (resource === "look:*") return "reading any site"
  if (resource.startsWith("look:")) return `reading ${resource.slice("look:".length)}`
  if (resource === "look") return "reading pages"
  if (resource === "handoff") return "handing the browser to you"
  return resource
}

/** Whether two rules are the same rule, so an agent's copy of a config rule is listed once. */
export function sameRule(a: PermissionRule, b: PermissionRule): boolean {
  return a.action === b.action && a.resource === b.resource && a.effect === b.effect
}

/** The read-only view for `/rules`: the mode, then each source's rules. Nothing here can be edited. */
export function rulesView(input: { mode: string; sources: ReadonlyArray<RuleSource> }): string {
  const lines = [`Mode: ${plain(input.mode)}`]
  const listed = input.sources.filter((source) => source.rules.length > 0)
  for (const source of listed) {
    lines.push("", plain(source.label), ...source.rules.map((rule) => `  ${ruleSentence(rule)}`))
  }
  if (listed.length === 0) lines.push("", "No permission rules are set. The mode still decides what is asked.")
  if (listed.length > 0) lines.push("", "Where two rules fit the same call, the one listed later counts.")
  lines.push("", "Read only: change rules in the config files, not here. Use the arrow keys to scroll the list.")
  return lines.join("\n")
}
