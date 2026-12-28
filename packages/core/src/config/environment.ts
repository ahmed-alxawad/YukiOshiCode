export * as ConfigEnvironment from "./environment.js"

import { isRecord } from "@yukioshi/util/record"

/**
 * Settings that the documented environment variables set, as a config document. The user chose them in their own
 * environment, so they layer above the files like the command line flags. A variable that is not set or is not
 * "1" or "true" changes nothing. Messages never contain the value of a variable, because it may be a secret.
 */
export interface Result {
  readonly config: Record<string, unknown>
  readonly errors: readonly string[]
}

type Env = Readonly<Record<string, string | undefined>>

const on = (value: string | undefined) => value !== undefined && ["1", "true"].includes(value.trim().toLowerCase())

/** Every variable that fromEnvironment reads. Tests clear them, so a harness's own settings do not reach the files. */
export const variables = [
  "YUKIOSHI_DISABLE_SHARE",
  "YUKIOSHI_DISABLE_AUTOCOMPACT",
  "YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS",
  "YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS",
  "YUKIOSHI_WEBSEARCH_PROVIDER",
  "YUKIOSHI_ENABLE_EXA",
  "YUKIOSHI_EXPERIMENTAL_EXA",
  "YUKIOSHI_ENABLE_PARALLEL",
  "YUKIOSHI_EXPERIMENTAL_PARALLEL",
  "YUKIOSHI_EXPERIMENTAL",
  "YUKIOSHI_BACKGROUND_SHELL",
  "YUKIOSHI_PERMISSION",
] as const

export function fromEnvironment(env: Env): Result {
  const config: Record<string, unknown> = {}
  const errors: string[] = []
  const subagents: Record<string, boolean> = {}

  if (on(env.YUKIOSHI_DISABLE_SHARE)) config.share = "disabled"
  if (on(env.YUKIOSHI_DISABLE_AUTOCOMPACT)) config.compaction = { auto: false }
  if (on(env.YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS)) subagents.parallel = true
  if (on(env.YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS)) subagents.background = true
  if (Object.keys(subagents).length) config.subagents = subagents
  // Web search is off by default. YUKIOSHI_WEBSEARCH_PROVIDER names a provider and wins; the YUKIOSHI_ENABLE_EXA and
  // YUKIOSHI_ENABLE_PARALLEL switches (and their older names, or YUKIOSHI_EXPERIMENTAL) choose Exa or Parallel.
  const searchProviders = ["exa", "firecrawl", "parallel", "perplexity", "random", "tavily", "tinyfish"]
  const named = env.YUKIOSHI_WEBSEARCH_PROVIDER?.trim().toLowerCase()
  const exa = on(env.YUKIOSHI_ENABLE_EXA) || on(env.YUKIOSHI_EXPERIMENTAL_EXA) || on(env.YUKIOSHI_EXPERIMENTAL)
  const parallel =
    on(env.YUKIOSHI_ENABLE_PARALLEL) || on(env.YUKIOSHI_EXPERIMENTAL_PARALLEL) || on(env.YUKIOSHI_EXPERIMENTAL)
  const provider =
    named !== undefined && searchProviders.includes(named) ? named : exa ? "exa" : parallel ? "parallel" : undefined
  if (provider) config.websearch = { provider }
  if (on(env.YUKIOSHI_BACKGROUND_SHELL)) config.background_shell = { enabled: true }

  const permission = env.YUKIOSHI_PERMISSION?.trim()
  if (permission) {
    try {
      const value: unknown = JSON.parse(permission)
      if (isRecord(value)) config.permission = value
      else errors.push("YUKIOSHI_PERMISSION must be a JSON object; it was ignored")
    } catch {
      errors.push("YUKIOSHI_PERMISSION is not valid JSON; it was ignored")
    }
  }

  return { config, errors }
}
