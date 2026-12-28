import type { Diagnostic } from "./client.js"

const MAX_PER_FILE = 20

const SEVERITY = ["ERROR", "WARN", "INFO", "HINT"] as const

export function pretty(diagnostic: Diagnostic) {
  const severity = SEVERITY[(diagnostic.severity ?? 1) - 1] ?? "ERROR"
  const line = diagnostic.range.start.line + 1
  const column = diagnostic.range.start.character + 1
  return `${severity} [${line}:${column}] ${diagnostic.message}`
}

/** Error-severity diagnostics only, as a block for the model. Empty when the file has none. */
export function report(file: string, issues: readonly Diagnostic[]) {
  const errors = issues.filter((item) => item.severity === 1)
  if (errors.length === 0) return ""
  const limited = errors.slice(0, MAX_PER_FILE)
  const more = errors.length - MAX_PER_FILE
  const suffix = more > 0 ? `\n... and ${more} more` : ""
  return `<diagnostics file="${file}">\n${limited.map(pretty).join("\n")}${suffix}\n</diagnostics>`
}
