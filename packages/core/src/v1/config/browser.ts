export * as ConfigBrowserV1 from "./browser"

import { Schema } from "effect"
import path from "node:path"
import { Global } from "../../global"
import { defaultDeps, ENGINES, findBrowser, hasNpx, type Deps } from "../../browser/find"
import type { ConfigMCPV1 } from "./mcp"

/**
 * The Playwright MCP server that drives the browser, pinned so that a new release (new tool names,
 * new defaults) changes nothing until it is chosen. To raise it: read the new release's licence and
 * tool list (`npm view @playwright/mcp@<version> license`), change this value, then run the browser tests.
 */
export const PLAYWRIGHT_MCP_VERSION = "0.0.88"

const SERVER = "browser"

/** Hosts a page may not reach unless webfetch's private-address rule is turned off (see allow_private). */
export const BLOCKED_ORIGINS = [
  "localhost*",
  "*.localhost*",
  "127.*",
  "0.0.0.0*",
  "10.*",
  "192.168.*",
  "172.{16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31}.*",
  "169.254.*",
  "[::1]*",
]

export const Engine = Schema.Literals(ENGINES)
export type Engine = Schema.Schema.Type<typeof Engine>

export const Info = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean).annotate({
    description: "Enable browser automation using the Playwright MCP server. Off by default.",
  }),
  headless: Schema.optional(Schema.Boolean).annotate({
    description: "Run browser in headless mode. Defaults to true.",
  }),
  engine: Schema.optional(Engine).annotate({
    description:
      "Browser to use (brave, chrome, chromium, msedge). Defaults to the first one installed, in that order.",
  }),
  executable: Schema.optional(Schema.String).annotate({
    description: "Path to the Brave, Chrome, Chromium or Edge program. Skips the search for an installed browser.",
  }),
  allow_private: Schema.optional(Schema.Boolean).annotate({
    description:
      "Let the browser open localhost and private-network addresses, as webfetch.allow_private does for webfetch. Off by default.",
  }),
})
export type Info = Schema.Schema.Type<typeof Info>

export type Permission = "allow" | "ask" | "deny"

/** Tools that only load a page or read what it shows. Everything else on the server asks first. */
const READ_TOOLS = [
  "browser_snapshot",
  "browser_navigate",
  "browser_navigate_back",
  "browser_navigate_forward",
  "browser_reload",
  "browser_find",
  "browser_console_messages",
]

// MCP tools are named <server>_<tool> (see mcp/catalog.ts), and the server's own tools start with "browser_".
const toolKey = (tool: string) => `${SERVER}_${tool}`

/** Permission defaults for every mode: reading a page is allowed, acting on it asks. */
export const permission: Record<string, Permission> = {
  [toolKey("browser_*")]: "ask",
  ...Object.fromEntries(READ_TOOLS.map((tool) => [toolKey(tool), "allow" as const])),
}

/** Plan mode does not act on pages, so it neither reads nor acts: the tools are hidden from the model. */
export const planPermission: Record<string, Permission> = {
  [toolKey("browser_*")]: "deny",
}

const PROGRAM_NAMES: Record<Engine, string> = {
  brave: "Brave",
  chrome: "Chrome",
  chromium: "Chromium",
  msedge: "Edge",
}

export type Resolution = { readonly server: ConfigMCPV1.Local } | { readonly problem: string }

/** The MCP server entry for the browser, or the reason it cannot start. Nothing is downloaded. */
export function resolve(info: Info, deps: Deps = defaultDeps): Resolution {
  if (!hasNpx(deps)) {
    return {
      problem:
        "browser control needs Node.js 20 or newer (npx). Install it from nodejs.org and start YukiOshi Code again.",
    }
  }
  const executable = executablePath(info, deps)
  if ("problem" in executable) return executable
  return { server: { type: "local", command: command(info, executable.path) } }
}

function executablePath(info: Info, deps: Deps): { readonly path: string } | { readonly problem: string } {
  if (info.executable !== undefined) {
    if (deps.exists(info.executable)) return { path: info.executable }
    return {
      problem: `browser.executable is not a file: ${info.executable}. Point it at the Brave, Chrome, Chromium or Edge program, or remove it.`,
    }
  }
  const found = findBrowser(info.engine, deps)
  if (found) return { path: found.path }
  if (info.engine) {
    const name = PROGRAM_NAMES[info.engine]
    return {
      problem: `${name} was not found. Install ${name}, or remove browser.engine to use the first of Brave, Chrome, Chromium or Edge that is installed.`,
    }
  }
  return {
    problem:
      "no Brave, Chrome, Chromium or Edge was found. Install one of them, or set browser.executable to the path of its program.",
  }
}

function command(info: Info, executable: string): string[] {
  const channel = info.engine === "chrome" || info.engine === "msedge" ? ["--browser", info.engine] : []
  return [
    "npx",
    "-y",
    `@playwright/mcp@${PLAYWRIGHT_MCP_VERSION}`,
    "--isolated",
    ...(info.headless !== false ? ["--headless"] : []),
    ...channel,
    "--executable-path",
    executable,
    // Pictures reach the model only through a tool that returns them; none is enabled by default.
    "--image-responses",
    "omit",
    // Snapshots and logs go to YukiOshi's temp folder, not into the project the server starts in.
    "--output-dir",
    path.join(Global.Path.tmp, "browser"),
    // Pages cannot add tools for the model to call.
    "--no-webmcp",
    ...(info.allow_private === true ? [] : ["--blocked-origins", BLOCKED_ORIGINS.join(";")]),
  ]
}
