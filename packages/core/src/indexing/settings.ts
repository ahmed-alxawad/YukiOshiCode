export * as IndexingSettings from "./settings.js"

import type { Entry } from "@yukioshi/schema/config"
import { IndexingConfig } from "@yukioshi/code-search/config"

export type Read = { readonly enabled: boolean; readonly config?: IndexingConfig; readonly error?: string }

/** The last document that sets `indexing` decides, as a whole section. Off unless it says `enabled: true`. */
export function read(entries: readonly Entry[]): Read {
  const last = entries.findLast((entry) => entry.type === "document" && entry.info.indexing !== undefined)
  const parsed = IndexingConfig.safeParse(last?.type === "document" ? (last.info.indexing ?? {}) : {})
  if (!parsed.success) return { enabled: false, error: parsed.error.message }
  return { enabled: parsed.data.enabled === true, config: parsed.data }
}
