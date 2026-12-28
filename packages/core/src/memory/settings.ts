export * as MemorySettings from "./settings.js"

import type { Entry } from "@yukioshi/schema/config"

export interface Settings {
  readonly enabled: boolean
  readonly maxChars?: number
}

/** Later config documents override earlier ones field by field, so a project can turn memory on or resize it. */
export function settings(entries: readonly Entry[]): Settings {
  return entries.reduce<Settings>(
    (merged, entry) => {
      if (entry.type !== "document" || entry.info.memory === undefined) return merged
      return {
        enabled: entry.info.memory.enabled ?? merged.enabled,
        maxChars: entry.info.memory.max_chars ?? merged.maxChars,
      }
    },
    { enabled: false },
  )
}
