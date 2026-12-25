import { createHash, randomUUID } from "node:crypto"
import { chmod, mkdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises"
import { extname, join } from "node:path"
import type { ConnectOptions, EmbeddedProgram } from "./api"
import { AgentsError } from "./errors"
import { ensureAgentsDir } from "./socket"

export function sha256Hex(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex")
}

/** The program to start: the path the caller gave, or the copy embedded in this release. */
export async function resolveProgram(
  options: Pick<ConnectOptions, "dataDir" | "program" | "embedded">,
): Promise<string> {
  if (options.program !== undefined) return requireFile(options.program)
  if (!options.embedded) {
    throw new AgentsError(
      "program",
      "This build of YukiOshi Code has no agent backend. Pass the path of yukioshi-agentd as the program option.",
    )
  }
  return installEmbedded(options.dataDir, options.embedded)
}

async function requireFile(path: string): Promise<string> {
  const info = await stat(path).catch((cause: unknown) => {
    throw new AgentsError("program", `No agent backend program at ${path}. Check the program option.`, { cause })
  })
  if (!info.isFile()) {
    throw new AgentsError("program", `${path} is not a file. Pass the path of yukioshi-agentd as the program option.`)
  }
  return path
}

/**
 * Copies the embedded program to `agents/bin` under a name with its hash, and returns that path.
 * The copy is checked before every start, so a damaged file is replaced instead of run. Two
 * processes may do this at once: each writes its own temporary file and renames it into place.
 */
export async function installEmbedded(dataDir: string, embedded: EmbeddedProgram): Promise<string> {
  const binDir = join(await ensureAgentsDir(dataDir), "bin")
  await mkdir(binDir, { recursive: true, mode: 0o700 })
  const target = join(binDir, `yukioshi-agentd-${embedded.sha256.slice(0, 16)}${extname(embedded.file)}`)
  if ((await fileHash(target)) === embedded.sha256) return target

  const bytes = await readFile(embedded.file).catch((cause: unknown) => {
    throw new AgentsError("program", "Cannot read the agent backend inside this YukiOshi Code build. Reinstall it.", {
      cause,
    })
  })
  if (sha256Hex(bytes) !== embedded.sha256) {
    throw new AgentsError(
      "program",
      "The agent backend inside this YukiOshi Code build does not match its checksum. Reinstall YukiOshi Code.",
    )
  }
  await writeAtomically(target, bytes, embedded.sha256)
  return target
}

async function fileHash(path: string): Promise<string | null> {
  const bytes = await readFile(path).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null
    throw new AgentsError("program", `Cannot read the agent backend copy at ${path}: ${error.message}`, {
      cause: error,
    })
  })
  return bytes === null ? null : sha256Hex(bytes)
}

async function writeAtomically(target: string, bytes: Uint8Array, sha256: string): Promise<void> {
  const temporary = `${target}.${process.pid}.${randomUUID()}.tmp`
  await writeFile(temporary, bytes)
  await chmod(temporary, 0o755)
  try {
    await rename(temporary, target)
  } catch (cause) {
    await rm(temporary, { force: true })
    // On Windows the rename fails while another process runs this program; its copy is good then.
    if ((await fileHash(target)) === sha256) return
    throw new AgentsError(
      "program",
      `Cannot write the agent backend to ${target}. Check the disk and its permissions.`,
      { cause },
    )
  }
}
