import { plain } from "@yukioshi/core/background-agents/format"

// For one line of output that holds text from outside (a plugin, a skill, a project's config): control characters
// are written as \xNN, so it cannot steer the terminal, and a line break cannot fake another line.
export function oneLine(text: string): string {
  return plain(text).replaceAll("\n", "\\n")
}
