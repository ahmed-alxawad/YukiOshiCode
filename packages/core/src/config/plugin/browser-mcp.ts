export * as ConfigBrowserMcpPlugin from "./browser-mcp.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Document, type Entry } from "@yukioshi/schema/config"
import { ConfigBrowser } from "@yukioshi/schema/config/browser"
import type { ServerConfig } from "@yukioshi/schema/mcp"
import { Global } from "@yukioshi/util/global"
import path from "node:path"
import { Effect, Stream } from "effect"
import { Config } from "../../config.js"
import { Mcp } from "../../mcp/index.js"
import { defaultDeps, findBrowser, hasNpx, type Deps } from "../../browser/find.js"

/**
 * The Playwright MCP server that drives the browser, pinned so that a new release (new tool names, new defaults)
 * changes nothing until it is chosen. To raise it: read the new release's licence and tool list
 * (`npm view @playwright/mcp@<version> license`), change this value, then run the browser tests.
 */
export const PLAYWRIGHT_MCP_VERSION = "0.0.88"

const SERVER = "browser"

/** Hosts a page may not reach unless `allow_private` is set. */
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

const PROGRAM_NAMES: Record<ConfigBrowser.Engine, string> = {
  brave: "Brave",
  chrome: "Chrome",
  chromium: "Chromium",
  msedge: "Edge",
}

export type Resolution = { readonly server: ServerConfig } | { readonly problem: string }

/**
 * The MCP server entry for the browser, or the reason it cannot start. Nothing is downloaded. `tmp` is the YukiOshi
 * temp folder, where the server writes its snapshots and logs.
 */
export function resolve(info: ConfigBrowser.Info, tmp: string, deps: Deps = defaultDeps): Resolution {
  if (!hasNpx(deps)) {
    return {
      problem:
        "browser control needs Node.js 20 or newer (npx). Install it from nodejs.org and start YukiOshi Code again.",
    }
  }
  const executable = executablePath(info, deps)
  if ("problem" in executable) return executable
  return { server: { type: "local", command: command(info, executable.path, tmp) } }
}

function executablePath(info: ConfigBrowser.Info, deps: Deps): { readonly path: string } | { readonly problem: string } {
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

function command(info: ConfigBrowser.Info, executable: string, tmp: string): string[] {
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
    path.join(tmp, "browser"),
    // Pages cannot add tools for the model to call.
    "--no-webmcp",
    ...(info.allow_private === true ? [] : ["--blocked-origins", BLOCKED_ORIGINS.join(";")]),
  ]
}

/** The merged browser setting of the loaded documents. */
const setting = (documents: Document[]): ConfigBrowser.Info | undefined => {
  const values = documents.flatMap((entry) => (entry.info.browser ? [entry.info.browser] : []))
  if (values.length === 0) return undefined
  return Object.assign({}, ...values)
}

/**
 * What the loaded documents ask for: a server, a reason it cannot start, or nothing when the setting is off or the
 * user named a server "browser" (the user's entry always wins, and nothing is logged for it).
 */
export const decide = (
  documents: Document[],
  tmp: string,
  deps: Deps = defaultDeps,
): { readonly server?: ServerConfig; readonly problem?: string } => {
  const browser = setting(documents)
  if (browser?.enabled !== true) return {}
  if (documents.some((entry) => entry.info.mcp?.servers?.[SERVER] !== undefined)) return {}
  const resolution = resolve(browser, tmp, deps)
  return "server" in resolution ? { server: resolution.server } : { problem: resolution.problem }
}

export const Plugin = define({
  id: "opencode.config.browser-mcp",
  effect: Effect.fn(function* (ctx) {
    yield* register(ctx.event.subscribe({ types: ["config.updated"] }))
  }),
})

export const register = Effect.fn("ConfigBrowserMcpPlugin.register")(function* (
  events: Stream.Stream<{ readonly type: string }, unknown>,
) {
  const config = yield* Config.Service
  const mcp = yield* Mcp.Service
  const global = yield* Global.Service
  // The resolution is worked out when the configuration loads, where a problem can be logged. The transform below is
  // synchronous and only copies the result.
  const loaded = { entries: [] as Entry[], server: undefined as ServerConfig | undefined }

  const load = (entries: Entry[]) =>
    Effect.gen(function* () {
      loaded.entries = entries
      const documents = entries.filter((entry): entry is Document => entry.type === "document")
      const result = decide(documents, global.tmp)
      loaded.server = result.server
      if (result.problem) yield* Effect.logWarning("browser control is on but cannot start", { problem: result.problem })
    })

  yield* events.pipe(
    Stream.filter((event) => event.type === "config.updated"),
    Stream.runForEach(() =>
      config.entries().pipe(
        Effect.flatMap(load),
        Effect.andThen(mcp.reload()),
        Effect.catchCause((cause) => Effect.logError("failed to reload browser MCP config", { cause })),
      ),
    ),
    Effect.ignore,
    Effect.forkScoped({ startImmediately: true }),
  )

  yield* load(yield* config.entries())
  yield* mcp.transform((editor) => {
    if (loaded.server && !editor.get(SERVER)) editor.set(SERVER, loaded.server)
  })
})
