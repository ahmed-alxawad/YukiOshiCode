import { execFile } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import { chmod, mkdir, readdir, readFile, readlink, rename, rm, stat, writeFile } from "node:fs/promises"
import { extname, join } from "node:path"
import { promisify } from "node:util"
import type { ConnectOptions, EmbeddedProgram } from "./api"
import { AgentsError } from "./errors"
import { ensureAgentsDir } from "./socket"

const execFileAsync = promisify(execFile)

/** A copy this recent may be starting right now, so it is kept even when no process runs it yet. */
const RECENT_COPY_MS = 60 * 60 * 1000
/** Windows and some systems refuse to delete a program that runs; such a copy is kept. */
const BUSY_CODES = new Set(["EBUSY", "EPERM", "ETXTBSY"])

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
  if ((await fileHash(target)) !== embedded.sha256) {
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
  }
  await removeOldCopies(binDir, target)
  return target
}

/**
 * Deletes the copies of other releases that no process runs. A copy stays while it is recent,
 * because another process may be about to start it, and while the system refuses to delete it.
 * Temporary files stay too: their install is still writing them.
 */
async function removeOldCopies(binDir: string, current: string): Promise<void> {
  const olds = (await readdir(binDir))
    .filter((name) => name.startsWith("yukioshi-agentd-") && !name.endsWith(".tmp"))
    .map((name) => join(binDir, name))
    .filter((path) => path !== current)
  if (olds.length === 0) return

  const running = await runningPrograms()
  for (const path of olds) {
    if (running.some((line) => line.includes(path))) continue
    if (await isRecent(path)) continue
    await rm(path).catch((cause: NodeJS.ErrnoException) => {
      if (cause.code === "ENOENT" || BUSY_CODES.has(cause.code ?? "")) return
      throw new AgentsError("program", `Cannot delete the old agent backend copy at ${path}: ${cause.message}`, {
        cause,
      })
    })
  }
}

async function isRecent(path: string): Promise<boolean> {
  const info = await stat(path).catch((cause: NodeJS.ErrnoException) => {
    if (cause.code === "ENOENT") return null
    throw new AgentsError("program", `Cannot read the agent backend copy at ${path}: ${cause.message}`, { cause })
  })
  return info === null || Date.now() - info.mtimeMs < RECENT_COPY_MS
}

/**
 * The program paths (Linux) or command lines (macOS) of the processes on this computer. Windows
 * has no such list here, so it returns nothing and relies on the refused deletion instead.
 */
async function runningPrograms(): Promise<string[]> {
  if (process.platform === "linux") {
    const pids = (await readdir("/proc")).filter((name) => /^\d+$/.test(name))
    const links = await Promise.all(pids.map((pid) => readlink(`/proc/${pid}/exe`).catch(() => null)))
    return links.filter((link): link is string => link !== null)
  }
  if (process.platform === "darwin") {
    const { stdout } = await execFileAsync("ps", ["-axo", "command="], { timeout: 5000 }).catch((cause: unknown) => {
      throw new AgentsError("program", "Cannot list the running programs to clean up old agent backends.", { cause })
    })
    return stdout.split("\n")
  }
  return []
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
