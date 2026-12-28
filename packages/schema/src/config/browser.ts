export * as ConfigBrowser from "./browser.js"

import { Schema } from "effect"
import { Permission } from "../permission.js"
import { optional } from "../schema.js"

// Chromium-family browsers the Playwright MCP server can drive. Nothing is downloaded: the search finds one that is
// already installed, or the user names one with `executable`.
export const Engine = Schema.Literals(["brave", "chrome", "chromium", "msedge"])
export type Engine = typeof Engine.Type

export class Info extends Schema.Class<Info>("Config.Browser")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description: "Enable browser automation using the Playwright MCP server. Off by default.",
  }),
  headless: Schema.Boolean.pipe(optional).annotate({
    description: "Run the browser in headless mode. Defaults to true.",
  }),
  engine: Engine.pipe(optional).annotate({
    description:
      "Browser to use (brave, chrome, chromium, msedge). Defaults to the first one installed, in that order.",
  }),
  executable: Schema.String.pipe(optional).annotate({
    description: "Path to the Brave, Chrome, Chromium or Edge program. Skips the search for an installed browser.",
  }),
  allow_private: Schema.Boolean.pipe(optional).annotate({
    description:
      "Let the browser open localhost and private-network addresses, as webfetch.allow_private does for webfetch. Off by default.",
  }),
}) {}

/** The server's own tools are named browser_<tool>, and the MCP server is named browser, so their permission key is browser_browser_<tool>. */
export const TOOL_PREFIX = "browser_browser_"

/** Tools that only load a page or read what it shows. Everything else on the server asks first. */
export const READ_TOOLS = [
  "snapshot",
  "navigate",
  "navigate_back",
  "navigate_forward",
  "reload",
  "find",
  "console_messages",
] as const

/** Permission defaults for every agent, placed before the agent's own and the user's rules: reading a page is allowed, acting on it asks. */
export const permissions: Permission.Ruleset = [
  { action: `${TOOL_PREFIX}*`, resource: "*", effect: "ask" },
  ...READ_TOOLS.map((tool) => ({ action: `${TOOL_PREFIX}${tool}`, resource: "*", effect: "allow" as const })),
]

/** Plan mode does not act on pages, so it neither reads nor acts: the tools are hidden from the model. */
export const planPermissions: Permission.Ruleset = [{ action: `${TOOL_PREFIX}*`, resource: "*", effect: "deny" }]
