export * as ConfigBrowserControl from "./browser-control.js"

import { Schema } from "effect"
import { Permission } from "../permission.js"
import { optional } from "../schema.js"

// Browser control lets the agent drive a real Chromium-family browser. Off by default, and a project can only switch it off.
export class Info extends Schema.Class<Info>("Config.BrowserControl")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description: "Let the agent control a browser on the user's machine. Off by default.",
  }),
  headless: Schema.Boolean.pipe(optional).annotate({
    description: "Run the controlled browser without a window. Defaults to true.",
  }),
  executable: Schema.String.pipe(optional).annotate({
    description: "Path to the Brave, Chrome, Chromium or Edge program the agent controls.",
  }),
  sign_in: Schema.Boolean.pipe(optional).annotate({
    description:
      "Let the agent ask to fill a saved sign-in of a site (user files only; every use asks). Off by default.",
  }),
}) {}

/**
 * The permission action of the Rust browser's tools (core/src/tool/plugin/browser-control.ts). Not `browser`: that
 * action is the desktop attachment's (plugin-browser), whose built-in hide rule would refuse every call of ours.
 */
export const PERMISSION = "browser_control"

/** The action name browser control had before `PERMISSION`. Only the user's deny and ask rules for it carry over. */
export const LEGACY_PERMISSION = "browser"

/**
 * Rules that carry over to `PERMISSION`: each user deny or ask for `LEGACY_PERMISSION` gets a copy for `PERMISSION`,
 * placed right after it so the last-match order stays the same. Allow rules never carry over, so nothing gets looser.
 * Rules a built-in plugin appends (marked with `Permission.PLUGIN_RULE`) are not the user's and are left out.
 */
export function carryOver(rules: Permission.Ruleset): Permission.Ruleset {
  return rules.flatMap((rule) =>
    rule.action === LEGACY_PERMISSION && (rule.effect === "deny" || rule.effect === "ask") && !isPluginRule(rule)
      ? [rule, { ...rule, action: PERMISSION }]
      : [rule],
  )
}

function isPluginRule(rule: Permission.Rule): boolean {
  return (rule as Record<PropertyKey, unknown>)[Permission.PLUGIN_RULE] === true
}

/** Read-only effect of the Rust browser: loading a page and reading what it shows. Every other effect asks. */
export const READ_RESOURCE = "look"

/**
 * The built-in question for every effect. It is its own object, so a check of an already granted host can leave exactly
 * this rule out (by identity) and still have the user's own rules and review mode apply.
 */
export const ASK_EVERY: Permission.Rule = { action: PERMISSION, resource: "*", effect: "ask" }

/**
 * Permission defaults for every agent, placed before the agent's own and the user's rules: a question for every effect
 * (opening a new site, clicking, typing into a password field), and reading is allowed. The program names the
 * permission of each call, so a question is not skipped when an agent allows everything.
 */
export const permissions: Permission.Ruleset = [
  ASK_EVERY,
  { action: PERMISSION, resource: READ_RESOURCE, effect: "allow" },
  // Reading the page of one site: `look:<host>`, checked with the site the session last opened. A user's rule for that
  // site (allow, ask or deny) comes after this default and wins.
  { action: PERMISSION, resource: `${READ_RESOURCE}:*`, effect: "allow" },
]

/** Plan mode does not act on pages, so it neither reads nor acts. */
export const planPermissions: Permission.Ruleset = [{ action: PERMISSION, resource: "*", effect: "deny" }]
