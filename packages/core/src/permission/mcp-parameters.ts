export * as McpParameters from "./mcp-parameters.js"

import type { Permission } from "@yukioshi/schema/permission"
import { Wildcard } from "../util/wildcard.js"
import type { Policy } from "./policy.js"

/**
 * Rules on one top-level parameter of an MCP tool call. A deny or ask rule whose resource is `<name>:<pattern>`, such as
 * `repo:acme*`, applies to a call when the call's parameter `name` matches the pattern (see `valueTexts`).
 *
 * Only tightening: a matching deny refuses the call and a matching ask makes it ask, whatever the other rules say. An
 * allow on a parameter is never applied here, so it cannot loosen anything. A rule without `:` in its resource, or whose
 * name part has `*` or `?`, is not a parameter rule and is left to the normal evaluation.
 */

const WILDCARDS = /[*?]/

/** The parameter name and value pattern of a rule's resource, or undefined when it names no single parameter. */
export function parse(resource: string): { readonly name: string; readonly pattern: string } | undefined {
  const colon = resource.indexOf(":")
  if (colon <= 0) return undefined
  const name = resource.slice(0, colon)
  if (WILDCARDS.test(name)) return undefined
  return { name, pattern: resource.slice(colon + 1) }
}

function rulesOf(policy: Policy): Permission.Rule[] {
  switch (policy._tag) {
    case "rules":
      return [...policy.rules]
    case "override":
      return [...rulesOf(policy.base), ...policy.next]
    case "fallback":
      return [...rulesOf(policy.base), ...rulesOf(policy.secondary)]
  }
}

/**
 * The texts a parameter value can match by. A list matches when one of its items does, and an object or a null is
 * matched by its JSON text, so that a deny on the parameter cannot be dodged by sending it in another shape.
 */
function valueTexts(value: unknown): string[] {
  if (Array.isArray(value)) return value.flatMap(valueTexts)
  if (typeof value === "object") return [JSON.stringify(value)]
  const text = String(value)
  return [text, text.trim()]
}

/**
 * The effect parameter rules give a request, or undefined when none applies. `deny` wins over `ask`. Only an MCP call
 * (`metadata.mcp` is set) is looked at; its arguments are `metadata.input`. Values are compared as data, so a `*` or `:`
 * inside a value is an ordinary character and cannot name another parameter.
 */
export function effect(
  policy: Policy,
  action: string,
  metadata: Readonly<Record<string, unknown>> | undefined,
): Permission.Effect | undefined {
  if (metadata?.["mcp"] === undefined) return undefined
  const args = metadata["input"]
  if (typeof args !== "object" || args === null || Array.isArray(args)) return undefined
  let result: Permission.Effect | undefined
  for (const rule of rulesOf(policy)) {
    if (rule.effect !== "deny" && rule.effect !== "ask") continue
    if (!Wildcard.match(action, rule.action)) continue
    const parsed = parse(rule.resource)
    if (!parsed) continue
    // A parameter name is compared without case, and a value without case or surrounding spaces: a server that
    // accepts `Repo` or `ACME` or ` acme` acts on `repo` or `acme` too.
    const name = parsed.name.toLowerCase()
    const values = Object.keys(args)
      .filter((key) => key.toLowerCase() === name)
      .flatMap((key) => valueTexts((args as Record<string, unknown>)[key]))
    if (!values.some((text) => Wildcard.match(text, parsed.pattern, true))) continue
    if (rule.effect === "deny") return "deny"
    result = "ask"
  }
  return result
}
