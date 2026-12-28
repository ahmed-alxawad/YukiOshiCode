import { childEnvironment } from "@yukioshi/util/child-env"
export * as McpEnvironment from "./environment.js"

// Variables a local MCP server needs to start an ordinary process. Everything else in the host environment
// (API keys, tokens, cloud credentials) stays out unless the server config names it.
const BASE_VARIABLES = new Set(["PATH", "HOME", "USER", "LANG", "TERM", "TMPDIR", "SHELL"])
const WINDOWS_BASE_VARIABLES = new Set(["SYSTEMROOT", "PATHEXT", "COMSPEC", "USERPROFILE", "APPDATA"])
const PROXY_VARIABLE = /^(?:ALL|FTP|GOPHER|HTTP|HTTPS|NO|SOCKS|WS|WSS)_PROXY$/i

function isBaseVariable(name: string, platform: NodeJS.Platform) {
  if (PROXY_VARIABLE.test(name)) return true
  if (platform === "win32") {
    const upper = name.toUpperCase()
    return BASE_VARIABLES.has(upper) || WINDOWS_BASE_VARIABLES.has(upper) || upper.startsWith("LC_")
  }
  return BASE_VARIABLES.has(name) || name.startsWith("LC_")
}

/** The host variables a local MCP server may inherit: the base set and proxy settings, never credentials. */
export function hostBase(
  parent: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): Record<string, string> {
  const base: Record<string, string> = {}
  for (const [name, value] of Object.entries(parent)) {
    if (value !== undefined && isBaseVariable(name, platform)) base[name] = value
  }
  return base
}

/**
 * The environment for a stdio server process. A local server starts from the host base, or from all of the host
 * variables when it opts in, and adds its own. A server on a workspace starts from that workspace's environment,
 * so host variables never cross into it; `extendEnv` tells the spawner which of the two it is.
 */
export function spawnEnvironment(
  local: boolean,
  configured: Readonly<Record<string, string>>,
  inheritAll: boolean,
  parent: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): { readonly env: Record<string, string>; readonly extendEnv: boolean } {
  if (!local) return { env: { ...configured }, extendEnv: true }
  const inherited = inheritAll ? hostAll(parent) : hostBase(parent, platform)
  return { env: { ...inherited, ...configured }, extendEnv: false }
}

/** Every host variable except YukiOshi's own passwords and sign-ins, which no server needs. */
function hostAll(parent: NodeJS.ProcessEnv): Record<string, string> {
  return childEnvironment({ parent })
}
