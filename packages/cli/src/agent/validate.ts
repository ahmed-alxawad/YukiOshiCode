import { existsSync, readFileSync, readdirSync } from "fs"
import path from "path"
import { parse as parseJsonc } from "jsonc-parser"
import { ConfigAgentDefinition } from "@yukioshi/core/config/agent-definition"
import { ConfigAgentTools } from "@yukioshi/core/config/agent-tools"
import { ConfigMarkdown } from "@yukioshi/core/config/markdown"

// `yukioshi agent validate`: checks the agent markdown files the config loader would read and reports what it
// would reject or ignore, and which of two files with one name wins. It reads the same sources as config loading
// in the same order (later wins): ~/.claude/agents (only with agent_sources: ["claude"]), the global config folder,
// project .claude folders, then project .yukioshi and .opencode folders, nearest last. Session agents from
// `run --agents` are not files and are not checked here.

const CONFIG_FILES = ["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"]
const SOURCE_FOLDERS = ["agent", "agents"]
// The names the loader reads come from core, the same place the loader reads them.
const knownKeys = ConfigAgentDefinition.FIELDS

export type AgentFileReport = {
  readonly file: string
  readonly name?: string
  readonly errors: string[]
  readonly warnings: string[]
}

export type ValidationReport = {
  readonly files: AgentFileReport[]
  readonly errors: number
  readonly warnings: number
}

export type ValidateOptions = {
  readonly cwd: string
  /** The global config folder (holds yukioshi.json and its agent folders). */
  readonly configDir: string
  /** The home folder (holds ~/.claude/agents when Claude folders are on). */
  readonly home: string
}

/** The folders to scan, lowest precedence first. `claude` marks a Claude-style folder. */
export function agentSources(options: ValidateOptions) {
  const claude = claudeFoldersOn(options.configDir)
  const sources: { readonly directory: string; readonly claude: boolean }[] = []
  if (claude) sources.push({ directory: path.join(options.home, ".claude"), claude: true })
  sources.push({ directory: options.configDir, claude: false })
  const projectDirs = projectAncestors(options.cwd)
  if (claude)
    for (const dir of projectDirs.toReversed()) {
      const folder = path.join(dir, ".claude")
      if (existsSync(folder)) sources.push({ directory: folder, claude: true })
    }
  for (const dir of projectDirs.toReversed()) {
    const folder = path.join(dir, ".yukioshi")
    if (existsSync(folder)) sources.push({ directory: folder, claude: false })
    const legacy = path.join(dir, ".opencode")
    if (existsSync(legacy)) sources.push({ directory: legacy, claude: false })
  }
  return sources
}

/** Project folders from `cwd` up to the filesystem root, nearest first. */
function projectAncestors(cwd: string) {
  const found: string[] = []
  for (let dir = path.resolve(cwd); ; dir = path.dirname(dir)) {
    found.push(dir)
    if (path.dirname(dir) === dir) break
  }
  return found
}

/** Whether a global config file sets agent_sources to include "claude". The last file that sets it wins. */
export function claudeFoldersOn(configDir: string) {
  let on = false
  for (const name of CONFIG_FILES) {
    const file = path.join(configDir, name)
    if (!existsSync(file)) continue
    const parsed = parseJsonc(readFileSync(file, "utf8")) as unknown
    if (typeof parsed !== "object" || parsed === null) continue
    const sources = (parsed as { agent_sources?: unknown }).agent_sources
    if (Array.isArray(sources)) on = sources.includes("claude")
  }
  return on
}

function markdownFiles(folder: string): string[] {
  const found: string[] = []
  const walk = (directory: string) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const full = path.join(directory, entry.name)
      if (entry.isDirectory()) walk(full)
      else if (entry.isFile() && entry.name.endsWith(".md")) found.push(full)
    }
  }
  try {
    walk(folder)
  } catch {
    return []
  }
  return found.toSorted()
}

/** Scans every source and returns one report per agent file. Pure apart from reading files. */
export function validateAgents(options: ValidateOptions): ValidationReport {
  const files: AgentFileReport[] = []
  for (const source of agentSources(options)) {
    // A Claude folder holds agents only, in its agents/ folder.
    for (const folderName of source.claude ? ["agents"] : SOURCE_FOLDERS) {
      const folder = path.join(source.directory, folderName)
      if (!existsSync(folder)) continue
      for (const file of markdownFiles(folder)) {
        files.push(checkFile(file, folder, source.claude))
      }
    }
  }
  // Later sources win: the last file with a name is the one used, the others are reported.
  const winners = new Map<string, string>()
  for (const report of files) if (report.name !== undefined) winners.set(report.name, report.file)
  const reported = files.map((report) => {
    const winner = report.name === undefined ? undefined : winners.get(report.name)
    if (report.name === undefined || winner === undefined || winner === report.file) return report
    return { ...report, warnings: [...report.warnings, `duplicate agent name "${report.name}"; ${winner} wins`] }
  })
  return {
    files: reported,
    errors: reported.reduce((count, report) => count + report.errors.length, 0),
    warnings: reported.reduce((count, report) => count + report.warnings.length, 0),
  }
}

function checkFile(file: string, folder: string, claude: boolean): AgentFileReport {
  let content: string
  try {
    content = readFileSync(file, "utf8")
  } catch {
    return { file, errors: ["the file could not be read"], warnings: [] }
  }
  const parsed = ConfigMarkdown.parseOption(content)
  if (!parsed) return { file, errors: ["frontmatter could not be read"], warnings: [] }
  const data = parsed.data as Record<string, unknown>
  const rel = path.relative(folder, file).replaceAll("\\", "/").replace(/\.md$/, "")
  const name = typeof data.name === "string" && data.name.trim() ? data.name.trim() : rel
  const outcome = ConfigAgentDefinition.fromFields({ name, data, body: parsed.content.trim(), claude })
  const warnings: string[] = []
  const errors: string[] = []
  if (outcome._tag === "Rejected") {
    errors.push(`not a valid agent: ${outcome.reason}`)
  } else {
    // Unknown fields are listed below for every file, so the decoder's own note about them is skipped.
    warnings.push(...outcome.notes.filter((note) => !note.startsWith("ignored unsupported agent fields")))
  }
  for (const key of Object.keys(data)) {
    if (!knownKeys.has(key)) warnings.push(`unknown frontmatter field "${key}"`)
  }
  if (typeof data.permissionMode === "string") {
    const mode = data.permissionMode.trim().toLowerCase()
    if (mode === "bypasspermissions") {
      const note = 'permissionMode "bypassPermissions" is not supported and is ignored'
      if (!warnings.includes(note)) warnings.push(note)
    } else if (!ConfigAgentTools.APPLIED_PERMISSION_MODES.has(mode)) {
      warnings.push(`permissionMode "${data.permissionMode}" is not supported and is ignored`)
    }
  }
  // A rejected file defines no agent, so it cannot clash with another file's name.
  return { file, name: errors.length === 0 ? name : undefined, errors, warnings }
}

/** The plain-text report: one line per problem, then a summary. */
export function formatText(report: ValidationReport): string {
  const lines: string[] = []
  for (const file of report.files) {
    for (const error of file.errors) lines.push(`${file.file}: error: ${error}`)
    for (const warning of file.warnings) lines.push(`${file.file}: warning: ${warning}`)
  }
  if (report.files.length === 0) lines.push("No agent files found.")
  else
    lines.push(
      `Checked ${report.files.length} agent ${report.files.length === 1 ? "file" : "files"}: ${report.errors} ${report.errors === 1 ? "error" : "errors"}, ${report.warnings} ${report.warnings === 1 ? "warning" : "warnings"}.`,
    )
  return lines.join("\n") + "\n"
}
