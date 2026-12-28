import { execFile } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import {
  appendFile,
  chmod,
  mkdir,
  readdir,
  readFile,
  readlink,
  realpath,
  rename,
  rm,
  stat,
  writeFile,
} from "node:fs/promises"
import { basename, dirname, extname, join } from "node:path"
import { promisify } from "node:util"
import type { ConnectOptions, EmbeddedProgram } from "./api"
import { AgentsError } from "./errors"
import { agentsDir, ensureAgentsDir, logPath } from "./socket"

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
  if (embedded.sandboxLauncher) await installLauncher(binDir, embedded.sandboxLauncher)
  await removeOldCopies(dataDir, binDir, target)
  return target
}

/** The file name the backend looks for beside itself (crates/agentd run.rs). */
export const LAUNCHER_NAME = "yukioshi-sandbox-windows.exe"

/**
 * Unpacks the Windows launcher beside the backend under its exact name. Checked by hash before every start; a copy that
 * is wrong or cannot be written is an error, so a job never starts without the sandbox it was promised.
 */
export async function installLauncher(
  binDir: string,
  launcher: { readonly file: string; readonly sha256: string },
  move: Move = rename,
): Promise<void> {
  const target = join(binDir, LAUNCHER_NAME)
  await removeMovedLaunchers(binDir)
  if ((await fileHash(target)) === launcher.sha256) return
  const bytes = await readFile(launcher.file).catch((cause: unknown) => {
    throw new AgentsError("program", "Cannot read the Windows sandbox launcher inside this YukiOshi Code build. Reinstall it.", { cause })
  })
  if (sha256Hex(bytes) !== launcher.sha256) {
    throw new AgentsError("program", "The Windows sandbox launcher inside this YukiOshi Code build does not match its checksum. Reinstall YukiOshi Code.")
  }
  await writeAtomically(target, bytes, launcher.sha256, (from, to) => replaceLauncher(from, to, move)).catch(
    (cause: unknown) => {
      throw new AgentsError("program", `Cannot write the Windows sandbox launcher to ${target}. Check the disk and its permissions.`, { cause })
    },
  )
}

type Move = (from: string, to: string) => Promise<void>

/**
 * Windows refuses to replace a program that runs, but lets it be renamed. A launcher of another release that still runs
 * is moved aside under a unique name, and the checked copy takes its place.
 */
async function replaceLauncher(from: string, target: string, move: Move): Promise<void> {
  try {
    await move(from, target)
  } catch (cause) {
    if (!BUSY_CODES.has(errorCode(cause)) && errorCode(cause) !== "EACCES") throw cause
    await move(target, `${target}.${randomUUID()}.old`)
    await move(from, target)
  }
}

/** Deletes the launchers moved aside earlier. One that still runs cannot be deleted and waits for a later start. */
async function removeMovedLaunchers(binDir: string): Promise<void> {
  const names = await readdir(binDir)
  const moved = names.filter((name) => name.startsWith(`${LAUNCHER_NAME}.`) && name.endsWith(".old"))
  await Promise.all(moved.map((name) => rm(join(binDir, name), { force: true }).catch(() => undefined)))
}

/**
 * Deletes the copies of other releases that no process runs. Problems never stop the start: they
 * are written to the backend log and the copy is kept. Nothing is deleted when the running programs
 * cannot be listed. Temporary files stay: their install is still writing them.
 */
export async function removeOldCopies(
  dataDir: string,
  binDir: string,
  target: string,
  listRunning: () => Promise<string[]> = runningPrograms,
): Promise<void> {
  const problems = await deleteUnusedCopies(binDir, basename(target), listRunning).catch((cause: unknown) => [
    `the old copies could not be checked (${errorText(cause)})`,
  ])
  if (problems.length > 0) await reportCleanup(dataDir, problems.join("; "))
}

const serviceRecord = (dataDir: string) => join(agentsDir(dataDir), "service-program")

/**
 * Remembers which copy the user's background service starts (undefined: the service was removed). The service file of
 * the system names that copy, so the cleanup after an update must keep it, running or not.
 */
export async function recordServiceProgram(dataDir: string, program: string | undefined): Promise<void> {
  if (program === undefined) return rm(serviceRecord(dataDir), { force: true })
  await ensureAgentsDir(dataDir)
  await writeFile(serviceRecord(dataDir), program)
}

/** The file name of the service's copy, or undefined when no service was installed. */
async function serviceCopy(binDir: string): Promise<string | undefined> {
  const record = join(dirname(binDir), "service-program")
  const program = await readFile(record, "utf8").catch((cause: unknown) => {
    if (errorCode(cause) === "ENOENT") return undefined
    throw cause
  })
  return program === undefined ? undefined : basename(program)
}

/** Returns the problems to report. Each copy is judged alone, so one failure does not stop the others. */
async function deleteUnusedCopies(
  binDir: string,
  current: string,
  listRunning: () => Promise<string[]>,
): Promise<string[]> {
  const service = await serviceCopy(binDir)
  const names = (await readdir(binDir)).filter(
    (name) => name.startsWith("yukioshi-agentd-") && !name.endsWith(".tmp") && name !== current && name !== service,
  )
  if (names.length === 0) return []

  let running: string[]
  try {
    running = await listRunning()
  } catch (cause) {
    return [`the running programs could not be listed (${errorText(cause)}), so nothing was deleted`]
  }

  const forms = await pathForms(binDir)
  const problems: string[] = []
  for (const name of names) {
    if (forms.some((dir) => running.some((line) => line.includes(join(dir, name))))) continue
    const problem = await deleteOldCopy(join(binDir, name))
    if (problem !== null) problems.push(problem)
  }
  return problems
}

/** The bin folder as given and, when it is reached through a link, as its real path. */
async function pathForms(binDir: string): Promise<string[]> {
  const real = await realpath(binDir)
  return real === binDir ? [binDir] : [binDir, real]
}

/** Returns why the copy was kept, or null when it is gone, too recent, or deleted. */
async function deleteOldCopy(path: string): Promise<string | null> {
  try {
    const info = await stat(path)
    // Another process may be starting this copy right now.
    if (Date.now() - info.mtimeMs < RECENT_COPY_MS) return null
    await rm(path)
    return null
  } catch (cause) {
    const code = errorCode(cause)
    if (code === "ENOENT" || BUSY_CODES.has(code)) return null
    return `${path} was kept (${errorText(cause)})`
  }
}

/** The start goes on without the cleanup, so its problems are written where the backend log is. */
async function reportCleanup(dataDir: string, text: string): Promise<void> {
  await appendFile(logPath(dataDir), `yukioshi: could not clean up old agent backend copies: ${text}\n`)
}

function errorCode(cause: unknown): string {
  return cause instanceof Error && "code" in cause && typeof cause.code === "string" ? cause.code : ""
}

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/**
 * The program paths (Linux) or command lines (macOS) of the processes on this computer. Windows
 * has no such list here, so it returns nothing and relies on the refused deletion instead.
 */
async function runningPrograms(): Promise<string[]> {
  if (process.platform === "linux") {
    const pids = (await readdir("/proc")).filter((name) => /^\d+$/.test(name))
    return linkedPrograms(pids, (pid) => readlink(`/proc/${pid}/exe`))
  }
  if (process.platform === "darwin") {
    const { stdout } = await execFileAsync("ps", ["-axo", "command="], { timeout: 5000 })
    return stdout.split("\n")
  }
  return []
}

/**
 * The program each process runs, as far as this user may read it. A process that has ended has no
 * link. A process of another user cannot be read (EACCES, EPERM); it cannot run our copy, because
 * the folder is private to this user (mode 0700). A root process could, but deleting a program
 * that runs is still safe on Linux: the process keeps the file it runs until it ends.
 */
export async function linkedPrograms(
  pids: string[],
  exeOf: (pid: string) => Promise<string>,
): Promise<string[]> {
  const links = await Promise.all(pids.map((pid) => exeOf(pid).catch(unreadableProcess)))
  return links.filter((link): link is string => link !== null)
}

function unreadableProcess(cause: unknown): null {
  if (["ENOENT", "ESRCH", "EACCES", "EPERM"].includes(errorCode(cause))) return null
  throw cause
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

async function writeAtomically(
  target: string,
  bytes: Uint8Array,
  sha256: string,
  move: (from: string, to: string) => Promise<void> = rename,
): Promise<void> {
  const temporary = `${target}.${process.pid}.${randomUUID()}.tmp`
  await writeFile(temporary, bytes)
    .then(() => chmod(temporary, 0o755))
    .catch(async (cause: unknown) => {
      // A full disk leaves part of the file behind.
      await rm(temporary, { force: true })
      throw new AgentsError("program", `Cannot write ${target}. Check the disk and its permissions.`, { cause })
    })
  try {
    await move(temporary, target)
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
