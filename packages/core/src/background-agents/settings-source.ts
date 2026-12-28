import type { ConfigBackgroundAgents } from "@yukioshi/schema/config/background-agents"
import { Effect } from "effect"
import { Config } from "../config.js"
import { narrowerOf, parseSettings } from "./settings.js"

type Entries = Parameters<typeof Config.latest>[0]
type Part = ConfigBackgroundAgents.Info

/**
 * The `background_agents` settings of some config entries. The one reader for the server, the TUI host and the CLI: each
 * passes the entries of the same location, so the same files and the same trust rules decide for all of them.
 *
 * Every document counts, not only the last one: a project's `background_agents` must not hide the user's network or
 * hosts. The network is the lowest level any document names, so a project can only narrow it. The hosts are the ones
 * the user's files name (the trust rules drop them from project files). The other fields are read per key, last wins.
 */
export function settingsOf(entries: Entries) {
  const parts: Part[] = entries.flatMap((entry) =>
    entry.type === "document" && entry.info.background_agents !== undefined ? [entry.info.background_agents] : [],
  )
  if (parts.length === 0) return parseSettings(undefined)
  const merged: Record<string, unknown> = {}
  for (const part of parts) Object.assign(merged, part)
  const levels = parts.flatMap((part) => (part.network === undefined ? [] : [part.network]))
  merged.network = levels.length === 0 ? undefined : levels.reduce(narrowerOf)
  merged.allow_hosts = parts.flatMap((part) => part.allow_hosts ?? [])
  return parseSettings(merged as unknown as Part)
}

/** The settings of the location the config service is bound to. */
export const settings = Effect.gen(function* () {
  const config = yield* Config.Service
  return settingsOf(yield* config.entries())
})
