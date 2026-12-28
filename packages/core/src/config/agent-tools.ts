export * as ConfigAgentTools from "./agent-tools.js"

import { isRecord } from "@yukioshi/util/record"

// Claude-style agent frontmatter (tools, disallowedTools, permissionMode, maxTurns, model aliases) turned into the
// permission record and fields that the agent schema already reads. Rules are last-match-wins, so the order below
// is the policy: explicit permission, then the tool allow-list, then permissionMode, then disallowedTools.

// Claude and Qwen tool names mapped to YukiOshi tool names (the legacy permission keys). Lookup is case-insensitive;
// unknown names pass through lowercased, and MCP names become their permission id.
const TOOL_PERMISSION: Record<string, string> = {
  read: "read",
  edit: "edit",
  write: "edit",
  multiedit: "edit",
  patch: "edit",
  bash: "bash",
  grep: "grep",
  glob: "glob",
  webfetch: "webfetch",
  websearch: "websearch",
  task: "task",
  todowrite: "todowrite",
  read_file: "read",
  read_many_files: "read",
  write_file: "edit",
  run_shell_command: "bash",
  grep_search: "grep",
  web_fetch: "webfetch",
  web_search: "websearch",
  todo_write: "todowrite",
}

export function toolPermission(name: string): string {
  const lowered = name.trim().toLowerCase()
  const known = TOOL_PERMISSION[lowered]
  if (known) return known
  if (lowered.startsWith("mcp__")) {
    // mcp__<server>__<tool> joins with a single underscore, as the MCP tool names do.
    return lowered
      .slice("mcp__".length)
      .split("__")
      .filter((part) => part.length > 0)
      .join("_")
      .replace(/[^a-z0-9_*-]/g, "_")
  }
  return lowered
}

const toolList = (tools: string | readonly unknown[]): string[] =>
  (typeof tools === "string" ? tools.split(",") : tools)
    .filter((item): item is string => typeof item === "string")
    .map((item) => item.trim())
    .filter((item) => item.length > 0)

// Plan mode keeps the read-only capabilities usable and denies what changes files, runs commands or leaves the project.
const PLAN_DENY = [
  "edit",
  "bash",
  "webfetch",
  "task",
  "delegate",
  "external_directory",
  "todowrite",
  "memory_save",
  "skill_save",
  "lsp",
  "skill",
]

/** Frontmatter names that `permissionFromFrontmatter` and the agent loader read and map. */
export const FIELDS: ReadonlySet<string> = new Set(["tools", "disallowedTools", "permissionMode", "maxTurns"])

/** permissionMode values that change the permission record. Others (bypassPermissions) are not applied. */
export const APPLIED_PERMISSION_MODES: ReadonlySet<string> = new Set(["acceptedits", "plan", "default"])

/** Model values that mean "no own model": the agent inherits the parent model. */
export const INHERIT_MODELS: ReadonlySet<string> = new Set(["inherit", "sonnet", "opus", "haiku"])

/**
 * The permission record for the Claude-style fields, or undefined when the file uses none of them.
 * `tools` as a record is not handled here: the legacy schema reads it directly.
 */
export function permissionFromFrontmatter(data: Record<string, unknown>): Record<string, unknown> | undefined {
  const tools = data.tools
  const allowlist = typeof tools === "string" || Array.isArray(tools)
  const mode = typeof data.permissionMode === "string" ? data.permissionMode.trim().toLowerCase() : undefined
  const disallowed = data.disallowedTools
  if (!allowlist && disallowed === undefined && mode !== "acceptedits" && mode !== "plan") return undefined

  const permission: Record<string, unknown> = isRecord(data.permission) ? { ...data.permission } : {}
  if (allowlist) {
    // An allow-list denies everything first, then allows only the names listed.
    permission["*"] = "deny"
    for (const name of toolList(tools)) permission[toolPermission(name)] = "allow"
  }
  if (mode === "acceptedits") permission.edit = "allow"
  if (mode === "plan") for (const key of PLAN_DENY) permission[key] = "deny"
  if (disallowed !== undefined) {
    const names = typeof disallowed === "string" || Array.isArray(disallowed) ? toolList(disallowed) : []
    for (const name of names) permission[toolPermission(name)] = "deny"
  }
  return permission
}
