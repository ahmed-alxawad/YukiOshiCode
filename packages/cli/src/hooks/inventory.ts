import fs from "node:fs/promises"
import path from "node:path"
import { parse, type ParseError } from "jsonc-parser"
import { Redact } from "@yukioshi/core/redact"

// Read-only view of the hooks in config files. Nothing here starts a process or sends a request: a command is only
// printed, an HTTP hook's address is only printed. Hooks in a project are not active until the project is trusted.

// Mirrors the event keys of core's hook config (ConfigHooks.Info). Kept here so this view has no runtime dependency.
export const HOOK_EVENTS = [
  "preToolUse",
  "postToolUse",
  "userPromptSubmit",
  "sessionStart",
  "stop",
  "subagentStart",
  "subagentStop",
  "preCompact",
  "notification",
] as const

// The config file names the loader reads, in each config folder.
export const CONFIG_FILES = ["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"] as const

export type HookRow = {
  readonly event: string
  readonly scope: "global" | "project"
  readonly type: "command" | "http"
  readonly active: boolean
  readonly reason?: string
  readonly detail: string
  readonly file: string
}

export type Inventory = { readonly rows: HookRow[]; readonly warnings: string[] }

// Keeps the scheme, host and path of a URL. Userinfo and the query string can carry tokens, so they are dropped.
export function maskUrl(raw: string) {
  try {
    const url = new URL(raw)
    return `${url.protocol}//${url.host}${url.pathname}${url.search ? "?(hidden)" : ""}`
  } catch {
    return "(invalid URL)"
  }
}

export function describeHook(hook: Record<string, unknown>): { type: "command" | "http"; detail: string } {
  if (hook.type === "http") {
    const headers = hook.headers && typeof hook.headers === "object" ? Object.keys(hook.headers) : []
    const names = headers.length ? `; headers: ${headers.join(", ")} (values hidden)` : ""
    return { type: "http", detail: `${maskUrl(String(hook.url ?? ""))}${names}` }
  }
  return { type: "command", detail: JSON.stringify(Redact.mask(String(hook.command ?? ""))) }
}

export async function inventory(input: {
  readonly globalDirs: readonly string[]
  readonly projectDirs: readonly string[]
  readonly projectStatus: "trusted" | "changed" | "untrusted"
}): Promise<Inventory> {
  const rows: HookRow[] = []
  const warnings: string[] = []
  const scopes: Array<{ scope: "global" | "project"; dirs: readonly string[] }> = [
    { scope: "global", dirs: input.globalDirs },
    { scope: "project", dirs: input.projectDirs },
  ]
  for (const { scope, dirs } of scopes) {
    for (const dir of dirs) {
      for (const name of CONFIG_FILES) {
        const file = path.join(dir, name)
        const text = await fs.readFile(file, "utf8").catch(() => undefined)
        if (text === undefined) continue
        const errors: ParseError[] = []
        const config: unknown = parse(text, errors, { allowTrailingComma: true })
        if (errors.length) {
          warnings.push(`could not parse ${file}; its hooks are not shown`)
          continue
        }
        const hooks = config && typeof config === "object" ? (config as Record<string, unknown>).hooks : undefined
        if (!hooks || typeof hooks !== "object") continue
        for (const [event, list] of Object.entries(hooks as Record<string, unknown>)) {
          if (!(HOOK_EVENTS as readonly string[]).includes(event)) {
            warnings.push(`unknown hook event "${event}" in ${file} is ignored`)
            continue
          }
          if (!Array.isArray(list)) continue
          for (const hook of list) {
            if (!hook || typeof hook !== "object") {
              warnings.push(`invalid hook entry for ${event} in ${file} is ignored`)
              continue
            }
            const described = describeHook(hook as Record<string, unknown>)
            const active = scope === "global" || input.projectStatus === "trusted"
            rows.push({
              event,
              scope,
              type: described.type,
              active,
              reason: active
                ? undefined
                : input.projectStatus === "changed"
                  ? "project changed since it was trusted; run yukioshi trust again"
                  : "project is not trusted; run yukioshi trust to allow its hooks",
              detail: described.detail,
              file,
            })
          }
        }
      }
    }
  }
  return { rows, warnings }
}

export function formatInventory(result: Inventory): string[] {
  const lines: string[] = []
  for (const row of result.rows) {
    const status = row.active ? "active" : "not active"
    lines.push(`${row.event}  ${row.scope}  ${status}  ${row.type}  ${row.detail}`)
    lines.push(`    from ${row.file}${row.reason ? ` (${row.reason})` : ""}`)
  }
  for (const warning of result.warnings) lines.push(`warning: ${warning}`)
  if (!result.rows.length) lines.push("No hooks configured.")
  else {
    const active = result.rows.filter((row) => row.active).length
    lines.push(`${result.rows.length} hook(s): ${active} active, ${result.rows.length - active} not active. No hook was run.`)
  }
  return lines
}
