import { ProjectTrust } from "@yukioshi/core/project/trust"
import { access } from "node:fs/promises"
import { EOL } from "node:os"
import path from "node:path"

const INSTRUCTION_NAMES = ["AGENTS.md", "CLAUDE.md"]

async function exists(file: string) {
  return access(file).then(
    () => true,
    () => false,
  )
}

/** Whether the folder or an ancestor up to the project root holds an instruction file. */
async function hasInstructionFiles(directory: string, root: string) {
  const stop = path.resolve(root)
  let current = path.resolve(directory)
  for (;;) {
    for (const name of INSTRUCTION_NAMES) if (await exists(path.join(current, name))) return true
    if (current === stop) return false
    const parent = path.dirname(current)
    if (parent === current) return false
    current = parent
  }
}

/**
 * The one-line notice for a local run whose project instruction files are not loaded because the user has not
 * trusted the project. Undefined when the project is trusted or has no instruction files.
 */
export async function instructionNotice(directory: string, stateDir: string): Promise<string | undefined> {
  const root = await ProjectTrust.resolveRoot(directory).catch(() => undefined)
  if (!root) return undefined
  const status = await ProjectTrust.status(root, stateDir).catch(() => "untrusted" as const)
  if (status === "trusted") return undefined
  if (!(await hasInstructionFiles(directory, root))) return undefined
  return "Project instruction files (AGENTS.md, CLAUDE.md) were not loaded: this project is not trusted. Run `yukioshi trust` in the project folder to load them."
}

/** Writes the notice to stderr, never stdout, so JSON and stream output stay unchanged. */
export async function printInstructionNotice(
  directory: string,
  stateDir: string,
  write: (text: string) => void = (text) => process.stderr.write(text),
) {
  const line = await instructionNotice(directory, stateDir)
  if (line) write(line + EOL)
}
