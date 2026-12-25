// Installs, removes and reports the user service of the agent backend. Every write and every system command is
// reported: a failure of systemctl, launchctl or schtasks stops the command with its message, and the files it
// wrote are put back as they were.

import fs from "fs/promises"
import { realpathSync } from "fs"
import path from "path"
import {
  LAUNCHD_SERVICE_LABEL,
  SYSTEMD_UNIT_NAME,
  WINDOWS_TASK_NAME,
  launchdServicePlist,
  systemdUnit,
  windowsLauncherScript,
  windowsTaskXml,
  type UnixServiceInput,
} from "./service"
import { backendRunning } from "./service-run"

/**
 * The program the service starts. A Homebrew install is found under Cellar/<name>/<version>, which changes with
 * each upgrade, so the stable link in <prefix>/bin is used when it leads to the same file. Other paths are used as they are.
 */
export function stableProgram(execPath: string, resolve: (file: string) => string = realpathSync): string {
  const cellar = `${path.sep}Cellar${path.sep}`
  const at = execPath.indexOf(cellar)
  if (at < 0) return execPath
  const link = path.join(execPath.slice(0, at), "bin", path.basename(execPath))
  try {
    if (resolve(link) === resolve(execPath)) return link
  } catch {
    // The link is missing; the message below says what to do.
  }
  throw new Error(
    `${execPath} is in a versioned Homebrew folder, which changes with each upgrade. Link it as ${link} first, then install the service again.`,
  )
}

export interface CommandResult {
  readonly code: number
  readonly stdout: string
  readonly stderr: string
}

/** Runs a program without a shell. Throws only when the program cannot be started at all. */
export type CommandRunner = (argv: readonly string[]) => Promise<CommandResult>

export async function runCommand(argv: readonly string[]): Promise<CommandResult> {
  try {
    const proc = Bun.spawn([...argv], { stdout: "pipe", stderr: "pipe" })
    const [stdout, stderr, code] = await Promise.all([
      new Response(proc.stdout).text(),
      new Response(proc.stderr).text(),
      proc.exited,
    ])
    return { code, stdout, stderr }
  } catch (error) {
    throw new Error(`${argv[0]} could not be run: ${error instanceof Error ? error.message : String(error)}`)
  }
}

export interface ServiceContext {
  readonly platform: NodeJS.Platform
  readonly home: string
  readonly env: Record<string, string>
  readonly pathEnv: string
  /** The stable `yukioshi` program. Never the backend file, whose name changes with each update. */
  readonly binary: string
  readonly stateDir: string
  readonly dataDir: string
  readonly uid: number
  /** Windows account as `DOMAIN\name`. */
  readonly user: string
  readonly run: CommandRunner
}

const SUPPORTED = new Set<NodeJS.Platform>(["linux", "darwin", "win32"])

function assertSupported(platform: NodeJS.Platform): void {
  if (!SUPPORTED.has(platform)) throw new Error(`The agent service is not available on ${platform}.`)
}

function systemdUnitPath(ctx: ServiceContext): string {
  return path.join(ctx.env.XDG_CONFIG_HOME || path.join(ctx.home, ".config"), "systemd", "user", SYSTEMD_UNIT_NAME)
}

function launchdPlistPath(ctx: ServiceContext): string {
  return path.join(ctx.home, "Library", "LaunchAgents", `${LAUNCHD_SERVICE_LABEL}.plist`)
}

function windowsFolder(ctx: ServiceContext): string {
  return path.join(ctx.stateDir, "agents-service")
}

function unixInput(ctx: ServiceContext): UnixServiceInput {
  return { binary: ctx.binary, home: ctx.home, pathEnv: ctx.pathEnv, env: ctx.env }
}

/** The file that `service install` will write, as text, for the preview and the write. */
function unixFileText(ctx: ServiceContext): { file: string; text: string } {
  if (ctx.platform === "darwin") return { file: launchdPlistPath(ctx), text: launchdServicePlist(unixInput(ctx)) }
  return { file: systemdUnitPath(ctx), text: systemdUnit(unixInput(ctx)) }
}

/** The plain-words plan, printed before anything is written. */
export function servicePlan(ctx: ServiceContext): string[] {
  assertSupported(ctx.platform)
  const names = Object.keys(ctx.env)
  const carried = names.length > 0 ? names.join(", ") : "none"
  const common = [
    `The service starts ${ctx.binary} agents service run at sign-in. It starts the agent backend and keeps it running.`,
    `Settings passed on (names only): ${carried}. No keys or tokens are written.`,
    "Jobs and their data are not touched by install or remove.",
  ]
  if (ctx.platform === "win32") {
    const launcher = path.join(windowsFolder(ctx), "run.cmd")
    return [
      `Creates the launcher script ${launcher} (overwritten if it exists).`,
      `Creates the Task Scheduler task "${WINDOWS_TASK_NAME}" for ${ctx.user}, which runs the launcher at sign-in.`,
      ...common,
      "Remove with: yukioshi agents service remove",
    ]
  }
  const { file } = unixFileText(ctx)
  const command = ctx.platform === "darwin" ? "a LaunchAgent loaded with launchctl" : "a systemd user unit enabled and started with systemctl --user"
  return [
    `Creates ${file} (readable only by you), as ${command}.`,
    ...common,
    "Remove with: yukioshi agents service remove",
  ]
}

/** Throws with the command's own output when it fails. */
async function checked(ctx: ServiceContext, argv: readonly string[]): Promise<CommandResult> {
  const result = await ctx.run(argv)
  if (result.code !== 0) {
    const detail = (result.stderr || result.stdout).trim()
    throw new Error(`${argv.join(" ")} failed (exit ${result.code})${detail ? `: ${detail}` : ""}`)
  }
  return result
}

async function readOrNull(file: string): Promise<string | null> {
  try {
    return await fs.readFile(file, "utf8")
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null
    throw error
  }
}

/** Writes the file so that only the owner can read it. The mode is set again, since an existing file keeps its old one. */
export async function writeOwnerOnly(file: string, content: string | Buffer): Promise<void> {
  await fs.mkdir(path.dirname(file), { recursive: true, mode: 0o700 })
  const temporary = `${file}.${process.pid}.tmp`
  await fs.writeFile(temporary, content, { mode: 0o600 })
  await fs.chmod(temporary, 0o600)
  await fs.rename(temporary, file)
}

/** Puts a file back as it was before a failed install: its old text, or no file at all. */
async function restore(file: string, previous: string | null): Promise<void> {
  if (previous === null) {
    await fs.rm(file, { force: true })
    return
  }
  await writeOwnerOnly(file, previous)
}

/** Runs each rollback step even when an earlier one fails, and returns what failed. */
async function rollback(steps: ReadonlyArray<() => Promise<unknown>>): Promise<string[]> {
  const problems: string[] = []
  for (const step of steps) {
    await step().catch((error: unknown) => {
      problems.push(errorText(error))
    })
  }
  return problems
}

/** The error the user sees: the failure itself, and whether the earlier state could be put back. */
function failure(error: unknown, problems: readonly string[]): Error {
  const outcome = problems.length === 0 ? "The earlier state was put back." : `Putting the earlier state back also failed: ${problems.join("; ")}`
  return new Error(`${errorText(error)} ${outcome}`)
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function isNotFound(result: CommandResult): boolean {
  return /cannot find|does not exist|not found|could not find/i.test(`${result.stderr}\n${result.stdout}`)
}

async function installSystemd(ctx: ServiceContext): Promise<string[]> {
  const { file, text } = unixFileText(ctx)
  const previous = await readOrNull(file)
  const wasEnabled = (await ctx.run(["systemctl", "--user", "is-enabled", SYSTEMD_UNIT_NAME])).stdout.trim() === "enabled"
  try {
    await writeOwnerOnly(file, text)
    await checked(ctx, ["systemctl", "--user", "daemon-reload"])
    await checked(ctx, ["systemctl", "--user", "enable", SYSTEMD_UNIT_NAME])
    await checked(ctx, ["systemctl", "--user", "restart", SYSTEMD_UNIT_NAME])
  } catch (error) {
    const problems = await rollback([
      () => restore(file, previous),
      () => checked(ctx, ["systemctl", "--user", "daemon-reload"]),
      () =>
        wasEnabled
          ? checked(ctx, ["systemctl", "--user", "restart", SYSTEMD_UNIT_NAME])
          : checked(ctx, ["systemctl", "--user", "disable", "--now", SYSTEMD_UNIT_NAME]),
    ])
    throw failure(error, problems)
  }
  return [
    `Installed ${file} and started the service.`,
    "Linux: the backend ends when you sign out, unless lingering is enabled for your user.",
    "YukiOshi Code does not enable lingering for you. To keep the backend running after sign-out, run:",
    `  loginctl enable-linger ${ctx.env.USER ?? "<your user>"}`,
  ]
}

async function installLaunchd(ctx: ServiceContext): Promise<string[]> {
  const { file, text } = unixFileText(ctx)
  const domain = `gui/${ctx.uid}`
  const previous = await readOrNull(file)
  const wasLoaded = (await ctx.run(["launchctl", "print", `${domain}/${LAUNCHD_SERVICE_LABEL}`])).code === 0
  try {
    await writeOwnerOnly(file, text)
    if (wasLoaded) await checked(ctx, ["launchctl", "bootout", domain, file])
    await checked(ctx, ["launchctl", "bootstrap", domain, file])
  } catch (error) {
    const problems = await rollback([
      () => restore(file, previous),
      () => (wasLoaded ? checked(ctx, ["launchctl", "bootstrap", domain, file]) : Promise.resolve()),
    ])
    throw failure(error, problems)
  }
  return [`Installed ${file} and loaded it with launchctl.`]
}

/**
 * The Windows install writes the launcher script and a task that runs it. Only the launcher is put back on a
 * failure: a task that Task Scheduler refused to create was never registered, and an older task is kept.
 * The task starts at the next sign-in, so the command does not start it now.
 */
async function installWindows(ctx: ServiceContext): Promise<string[]> {
  const launcher = path.join(windowsFolder(ctx), "run.cmd")
  const taskFile = path.join(windowsFolder(ctx), "task.xml")
  const script = windowsLauncherScript({ binary: ctx.binary, env: ctx.env })
  const xml = windowsTaskXml(launcher, ctx.user)
  const previous = await readOrNull(launcher)
  try {
    await writeOwnerOnly(launcher, script)
    // Task Scheduler reads UTF-16 with a byte order mark.
    await writeOwnerOnly(taskFile, Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(xml, "utf16le")]))
    await checked(ctx, ["schtasks", "/Create", "/TN", WINDOWS_TASK_NAME, "/XML", taskFile, "/F"])
  } catch (error) {
    const problems = await rollback([() => restore(launcher, previous)])
    throw failure(error, problems)
  } finally {
    await fs.rm(taskFile, { force: true })
  }
  return [`Created the task "${WINDOWS_TASK_NAME}". It starts at your next sign-in.`]
}

export async function installService(ctx: ServiceContext): Promise<string[]> {
  assertSupported(ctx.platform)
  if (ctx.platform === "win32") return installWindows(ctx)
  if (ctx.platform === "darwin") return installLaunchd(ctx)
  return installSystemd(ctx)
}

async function removeSystemd(ctx: ServiceContext): Promise<string[]> {
  const file = systemdUnitPath(ctx)
  if ((await readOrNull(file)) === null) return ["The service is not installed. Nothing to remove."]
  await checked(ctx, ["systemctl", "--user", "disable", "--now", SYSTEMD_UNIT_NAME])
  await fs.rm(file, { force: true })
  await checked(ctx, ["systemctl", "--user", "daemon-reload"])
  return [`Stopped and disabled the service and removed ${file}. Jobs and data are kept.`]
}

async function removeLaunchd(ctx: ServiceContext): Promise<string[]> {
  const file = launchdPlistPath(ctx)
  if ((await readOrNull(file)) === null) return ["The service is not installed. Nothing to remove."]
  const target = `gui/${ctx.uid}/${LAUNCHD_SERVICE_LABEL}`
  if ((await ctx.run(["launchctl", "print", target])).code === 0) {
    await checked(ctx, ["launchctl", "bootout", `gui/${ctx.uid}`, file])
  }
  await fs.rm(file, { force: true })
  return [`Unloaded the service and removed ${file}. Jobs and data are kept.`]
}

async function removeWindows(ctx: ServiceContext): Promise<string[]> {
  const query = await ctx.run(["schtasks", "/Query", "/TN", WINDOWS_TASK_NAME])
  if (query.code !== 0) {
    if (isNotFound(query)) return ["The service is not installed. Nothing to remove."]
    throw new Error(`schtasks /Query failed (exit ${query.code}): ${(query.stderr || query.stdout).trim()}`)
  }
  const end = await ctx.run(["schtasks", "/End", "/TN", WINDOWS_TASK_NAME])
  if (end.code !== 0 && !/not running/i.test(`${end.stderr}\n${end.stdout}`)) {
    throw new Error(`schtasks /End failed (exit ${end.code}): ${(end.stderr || end.stdout).trim()}`)
  }
  await checked(ctx, ["schtasks", "/Delete", "/TN", WINDOWS_TASK_NAME, "/F"])
  await fs.rm(path.join(windowsFolder(ctx), "run.cmd"), { force: true })
  return [`Deleted the task "${WINDOWS_TASK_NAME}". Jobs and data are kept.`]
}

export async function removeService(ctx: ServiceContext): Promise<string[]> {
  assertSupported(ctx.platform)
  if (ctx.platform === "win32") return removeWindows(ctx)
  if (ctx.platform === "darwin") return removeLaunchd(ctx)
  return removeSystemd(ctx)
}

/** Reports what is installed and whether a backend runs now. A stopped service is a status, not an error. */
export async function serviceStatus(ctx: ServiceContext): Promise<string[]> {
  assertSupported(ctx.platform)
  const running = (await backendRunning(ctx.dataDir)) ? "yes" : "no"
  const lines: string[] = []
  if (ctx.platform === "win32") {
    const query = await ctx.run(["schtasks", "/Query", "/TN", WINDOWS_TASK_NAME, "/FO", "LIST"])
    if (query.code !== 0 && !isNotFound(query)) {
      throw new Error(`schtasks /Query failed (exit ${query.code}): ${(query.stderr || query.stdout).trim()}`)
    }
    lines.push(query.code === 0 ? `Task "${WINDOWS_TASK_NAME}": installed.` : "Task: not installed.")
  } else if (ctx.platform === "darwin") {
    const file = launchdPlistPath(ctx)
    const installed = (await readOrNull(file)) !== null
    const loaded = (await ctx.run(["launchctl", "print", `gui/${ctx.uid}/${LAUNCHD_SERVICE_LABEL}`])).code === 0
    lines.push(`Installed: ${installed ? "yes" : "no"} (${file}). Loaded: ${loaded ? "yes" : "no"}.`)
  } else {
    const file = systemdUnitPath(ctx)
    const installed = (await readOrNull(file)) !== null
    const enabled = await ctx.run(["systemctl", "--user", "is-enabled", SYSTEMD_UNIT_NAME])
    const active = await ctx.run(["systemctl", "--user", "is-active", SYSTEMD_UNIT_NAME])
    lines.push(
      `Installed: ${installed ? "yes" : "no"} (${file}).`,
      `systemd: enabled ${enabled.stdout.trim() || "unknown"}, ${active.stdout.trim() || "unknown"}.`,
    )
  }
  lines.push(`Backend running now for this data folder: ${running}.`)
  return lines
}
