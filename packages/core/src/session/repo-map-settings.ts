export * as RepoMapSettings from "./repo-map-settings.js"

import path from "node:path"
import type { Entry } from "@yukioshi/schema/config"
import type { Config } from "./repo-map.js"

/** Reads `repo_map` from the user's global config only; a project cannot switch the map on for itself. */
export function settings(entries: readonly Entry[], globalConfigDirectory: string): Config {
  const root = path.resolve(globalConfigDirectory)
  return entries.reduce<Config>((merged, entry) => {
    if (entry.type !== "document" || entry.path === undefined) return merged
    if (path.resolve(path.dirname(entry.path)) !== root || entry.info.repo_map === undefined) return merged
    return {
      enabled: entry.info.repo_map.enabled ?? merged.enabled,
      tokens: entry.info.repo_map.tokens ?? merged.tokens,
    }
  }, {})
}
