// The `lsp` setting and what it enables. Kept free of services so that it can be tested on its own.
import type { Entry } from "@yukioshi/schema/config"
import type { ConfigLSP } from "@yukioshi/schema/config/lsp"
import { builtIns, isInside, type Info as ServerInfo } from "./server.js"

type ServerEntry = typeof ConfigLSP.Entry.Type

export type Setting = boolean | Record<string, ServerEntry> | undefined

/**
 * The effective `lsp` setting. Documents apply from lowest to highest priority: a boolean resets what came before it,
 * and an object merges per server name. Documents inside the project are skipped until the project is trusted.
 */
export function resolveSetting(entries: readonly Entry[], project: string, trusted: boolean): Setting {
  return entries.reduce<Setting>((result, entry) => {
    if (entry.type !== "document" || entry.info.lsp === undefined) return result
    if (!trusted && entry.path !== undefined && isInside(entry.path, project)) return result
    const value = entry.info.lsp
    if (typeof value === "boolean") return value
    const previous = typeof result === "object" ? result : {}
    const merged: Record<string, ServerEntry> = { ...previous }
    for (const [name, item] of Object.entries(value)) merged[name] = { ...previous[name], ...item } as ServerEntry
    return merged
  }, undefined)
}

/** The servers a setting enables, with configured fields applied over the built-ins. Off unless `lsp` is set. */
export function plan(setting: Setting, options: { readonly ty: boolean }): ServerInfo[] {
  if (!setting) return []
  const servers = new Map<string, ServerInfo>(builtIns(options).map((server) => [server.id, server]))
  if (typeof setting === "object") {
    for (const [name, item] of Object.entries(setting)) {
      if ("disabled" in item && item.disabled === true) {
        servers.delete(name)
        continue
      }
      if (!("command" in item)) continue
      const existing = servers.get(name)
      servers.set(name, {
        id: name,
        command: item.command,
        extensions: item.extensions ?? existing?.extensions ?? [],
        markers: existing?.markers ?? [],
        untrusted: existing?.untrusted,
        env: item.env ?? existing?.env,
        initialization: item.initialization ?? existing?.initialization,
      })
    }
  }
  return [...servers.values()]
}

/**
 * Whether a server may start. An untrusted project may start only the servers that read project files without running
 * project code; a server the configuration adds is not in that list.
 */
export function mayStart(server: ServerInfo, trusted: boolean) {
  return trusted || server.untrusted === true
}

export { mayRun } from "../project/program.js"
