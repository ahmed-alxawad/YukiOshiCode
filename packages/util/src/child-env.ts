// The environment of every child program YukiOshi starts: formatters, hooks, local MCP servers, language servers and
// their installers, terminals, verification commands, slash-command shell parts, graphify and the Claude agent.
// YukiOshi's own passwords and sign-ins never reach a child. The user's other variables pass through unchanged,
// because those programs need them (PATH, proxies, toolchains, the user's own keys).

import { DEFAULT_PATHEXT } from "./path-program.js"

/** Variables of ours that carry the server password or a sign-in. No child program needs them. */
export const OWN_SECRET_VARIABLES: readonly string[] = [
  "YUKIOSHI_PASSWORD",
  "YUKIOSHI_SERVER_PASSWORD",
  "YUKIOSHI_AUTH_CONTENT",
  "YUKIOSHI_API_KEY",
  "YUKIOSHI_SSH_ASKPASS_TOKEN",
]

const HIDE_LIST_VARIABLE = "YUKIOSHI_SHELL_HIDE_ENV"

type Variables = Readonly<Record<string, string | undefined>>

/** Names listed (comma separated) in YUKIOSHI_SHELL_HIDE_ENV of the host or of the call. */
export function hiddenNames(...sources: readonly (Variables | undefined)[]): Set<string> {
  const names = sources.flatMap((source) => (source?.[HIDE_LIST_VARIABLE] ?? "").split(","))
  return new Set(names.map((name) => name.trim()).filter((name) => name !== ""))
}

export interface ChildEnvironmentOptions {
  /** The host environment to start from. Defaults to this process's own. */
  readonly parent?: NodeJS.ProcessEnv
  /** The platform whose naming rules apply. Defaults to this process's. Windows compares names without case. */
  readonly platform?: NodeJS.Platform
  /** Variables the caller sets for this one program. They win over the host's. */
  readonly extra?: Variables
  /** Names of ours that this program does need, such as a sign-in the Claude agent passes to its own CLI. */
  readonly keep?: readonly string[]
}

/**
 * The complete environment for one child program. Callers pass it with `extendEnv: false` (or the equivalent of
 * `env` without inheritance): an environment that is merged onto the host again would bring the secrets back.
 */
export function childEnvironment(options: ChildEnvironmentOptions = {}): Record<string, string> {
  const parent = options.parent ?? process.env
  // Windows names are case-insensitive: Path and PATH are one variable there, so only one of them may reach the child.
  const insensitive = (options.platform ?? process.platform) === "win32"
  const key = (name: string) => (insensitive ? name.toUpperCase() : name)
  const hidden = new Set([...hiddenNames(parent, options.extra)].map(key))
  const secrets = new Set(OWN_SECRET_VARIABLES.map(key))
  const kept = new Set((options.keep ?? []).map(key))
  const env: Record<string, string> = {}
  for (const [name, value] of Object.entries(parent)) {
    if (value === undefined || hidden.has(key(name))) continue
    if (secrets.has(key(name)) && !kept.has(key(name))) continue
    env[name] = value
  }
  for (const [name, value] of Object.entries(options.extra ?? {})) {
    if (value === undefined) continue
    // The caller's value replaces the host's variable of the same name, whatever its case.
    for (const existing of Object.keys(env)) if (key(existing) === key(name)) delete env[existing]
    env[name] = value
  }
  // Without PATHEXT, PowerShell opens a program in a window of its own: no output, no waiting, and exit code 0.
  if (insensitive && !Object.keys(env).some((name) => key(name) === "PATHEXT")) env.PATHEXT = DEFAULT_PATHEXT
  return env
}
