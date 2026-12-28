export * as HookSources from "./sources.js"

import path from "node:path"
import type { Entry } from "@yukioshi/schema/config"
import type { ConfigHooks } from "@yukioshi/schema/config/hooks"
import { CONFIG_KEYS, type EventName, type HookSet } from "./runner.js"

/** Whether a config document is the user's own global config, the only place a private-address opt-in counts. */
export function isGlobal(entry: Entry, globalConfig: string) {
  return (
    entry.type === "document" &&
    entry.path !== undefined &&
    path.resolve(path.dirname(entry.path)) === path.resolve(globalConfig)
  )
}

/** Whether any project (non-global) document declares hooks. Only then is the trust status worth reading. */
export function hasProjectHooks(entries: readonly Entry[], globalConfig: string) {
  return entries.some(
    (entry) => entry.type === "document" && !isGlobal(entry, globalConfig) && hookInfoOf(entry) !== undefined,
  )
}

function hookInfoOf(entry: Entry): ConfigHooks.Info | undefined {
  if (entry.type !== "document") return undefined
  return entry.info.hooks
}

/**
 * The hooks that apply, merged from the config documents in priority order. Global documents always apply. Project
 * documents apply only when the project is trusted, and their HTTP hooks lose the private-address opt-in, which only
 * the global config may give.
 */
export function hookSet(entries: readonly Entry[], globalConfig: string, trusted: boolean): HookSet {
  const merged: Partial<Record<EventName, ConfigHooks.Hook[]>> = {}
  for (const entry of entries) {
    const info = hookInfoOf(entry)
    if (!info) continue
    const global = isGlobal(entry, globalConfig)
    if (!global && !trusted) continue
    for (const [event, configKey] of Object.entries(CONFIG_KEYS) as Array<[EventName, keyof ConfigHooks.Info]>) {
      const list = info[configKey]
      if (!list?.length) continue
      const kept = global ? list : list.map(withoutPrivateOptIn)
      merged[event] = [...(merged[event] ?? []), ...kept]
    }
  }
  return merged
}

function withoutPrivateOptIn(hook: ConfigHooks.Hook): ConfigHooks.Hook {
  return "type" in hook && hook.type === "http" ? { ...hook, allowPrivateAddress: undefined } : hook
}
