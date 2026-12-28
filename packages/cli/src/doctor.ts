import { execFile } from "node:child_process"
import { childEnvironment } from "@yukioshi/util/child-env"
import { findProgram } from "@yukioshi/util/path-program"
import { access, constants, open, readFile, unlink, writeFile } from "node:fs/promises"
import path from "node:path"
import { Effect } from "effect"
import { parse, type ParseError } from "jsonc-parser"
import type { ConfigSandbox } from "@yukioshi/schema/config/sandbox"
import * as ShellSandbox from "../../core/src/shell-sandbox"
import type { EmbeddedProgram, VmOptions } from "@yukioshi/agents"
import { backendChecks, nestingCheck } from "./agents/doctor-lines"
import { YUKIOSHI_VERSION } from "./version"
import { ConfigVariable } from "@yukioshi/core/config/variable"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"

// "hint" is information plus a next step for the user; it never fails the run.
export type DoctorStatus = "ok" | "problem" | "skipped" | "hint"
export type DoctorCheck = { name: string; status: DoctorStatus; detail: string; path?: string }
export type DoctorReport = { version: string; ok: boolean; checks: DoctorCheck[] }

export type DoctorInput = {
  cwd?: string
  env?: NodeJS.ProcessEnv
  platform?: NodeJS.Platform
  paths: { config: string; state: string; database?: string }
  command?: (name: string) => string | null
  network?: boolean
  fetch?: (url: string) => Promise<Response>
  executable?: string
  installationMethod?: string
  /** The agent backend built into this program, or null when the build has none. */
  backend?: EmbeddedProgram | null
}

// Config files the CLI reads. Keep in step with the config discovery in packages/core/src/config/discovery.ts.
const configNames = ["yukioshi.json", "yukioshi.jsonc", "opencode.json", "opencode.jsonc", "config.json"]
const providerHosts: Record<string, string> = {
  ANTHROPIC_API_KEY: "https://api.anthropic.com",
  OPENAI_API_KEY: "https://api.openai.com",
  GOOGLE_API_KEY: "https://generativelanguage.googleapis.com",
  GEMINI_API_KEY: "https://generativelanguage.googleapis.com",
  XAI_API_KEY: "https://api.x.ai",
}
const providerEnvNames = new Set([
  ...Object.keys(providerHosts),
  "AZURE_API_KEY",
  "CEREBRAS_API_KEY",
  "COHERE_API_KEY",
  "DEEPINFRA_API_KEY",
  "DEEPSEEK_API_KEY",
  "FIREWORKS_API_KEY",
  "GROQ_API_KEY",
  "MISTRAL_API_KEY",
  "OPENROUTER_API_KEY",
  "PERPLEXITY_API_KEY",
  "TOGETHER_API_KEY",
  "YUKIOSHI_API_KEY",
])

// Reports whether a config holds a provider key. The value itself is never returned.
function hasProviderKey(value: unknown): boolean {
  if (typeof value === "string") return value.trim().length > 0
  if (Array.isArray(value)) return value.some(hasProviderKey)
  if (!value || typeof value !== "object") return false
  return Object.entries(value).some(([name, child]) => {
    if (name === "key" || name === "apiKey" || name === "apiKeys") return hasProviderKey(child)
    return child !== null && typeof child === "object" && hasProviderKey(child)
  })
}

function configHasProviderKey(text: string) {
  const errors: { error: number; offset: number; length: number }[] = []
  const parsed = parse(text, errors, { allowTrailingComma: true }) as { provider?: unknown } | undefined
  return errors.length === 0 && hasProviderKey(parsed?.provider)
}

const NESTING_PROBE_TIMEOUT_MS = 5000

function runsBwrap(program: string, args: string[]): Promise<boolean> {
  return new Promise((resolve) => {
    execFile(program, args, { env: childEnvironment(), timeout: NESTING_PROBE_TIMEOUT_MS }, (error) => resolve(!error))
  })
}

async function nestingProbe(program: string) {
  const level = ["--ro-bind", "/", "/", "--unshare-user", "--"]
  const single = await runsBwrap(program, [...level, "/bin/true"])
  if (!single) return { single, nested: false }
  return { single, nested: await runsBwrap(program, [...level, program, ...level, "/bin/true"]) }
}

// The sandbox settings of the global config, as the shell tool reads them. Project files can only tighten them,
// so the check starts from the global file.
async function globalShellSettings(configDir: string) {
  const found: { sandbox?: ConfigSandbox.Info; backend?: string; vm?: VmOptions } = {}
  for (const name of configNames) {
    const text = await readFile(path.join(configDir, name), "utf8").catch(() => undefined)
    if (text === undefined) continue
    const errors: { error: number; offset: number; length: number }[] = []
    const parsed = parse(text, errors, { allowTrailingComma: true }) as
      | { sandbox?: ConfigSandbox.Info; shell_options?: { backend?: string }; background_agents?: { vm?: VmOptions } }
      | undefined
    if (errors.length > 0) continue
    found.sandbox ??= parsed?.sandbox
    found.backend ??= parsed?.shell_options?.backend
    found.vm ??= parsed?.background_agents?.vm
  }
  return found
}

function describeSandbox(state: ShellSandbox.State) {
  if (state.kind === "on" && state.profile.windows === "appcontainer")
    return "on: shell commands run inside a Windows AppContainer, which opens only the project, listed folders and system folders"
  if (state.kind === "on" && process.platform === "win32")
    return "on: shell commands run inside the Windows sandbox, which limits writing only; they can read your files, sign-in data included"
  if (state.kind === "on") return "on: shell commands run inside the OS sandbox"
  if (state.kind === "off") return "off: shell commands run without an OS sandbox"
  return state.notice
}

// Parsed the way the program loads them, so what is reported here is what it skips.
async function readSettings(file: string): Promise<{ path: string; error?: string; value?: unknown }> {
  const text = await readFile(file, "utf8").catch(() => undefined)
  if (text === undefined) return { path: file, error: "it cannot be read" }
  const substituted = ConfigVariable.substituteEnv(text)
  const errors: ParseError[] = []
  const value: unknown = parse(substituted, errors, { allowTrailingComma: true })
  if (!errors.length) return { path: file, value }
  const before = substituted.slice(0, errors[0]!.offset).split("\n")
  return { path: file, error: `not valid JSON at line ${before.length}, column ${before.at(-1)!.length + 1}` }
}

// Settings the program leaves out when it loads the file. Only the names are shown, never the values.
function skippedSettings(value: unknown) {
  return ConfigNormalize.normalize(value)
    .diagnostics.filter((item) => item.kind !== "conflict")
    .map((item) => `${item.path.join(".")}: ${item.message} (see docs/upgrade-from-0.4.md)`)
}

// Looks for config files in the folder and its parents, then in the config folder itself.
async function findConfigFiles(cwd: string, configDir: string) {
  const found: string[] = []
  const exists = (file: string) =>
    access(file, constants.R_OK).then(
      () => found.push(file),
      () => undefined,
    )
  let dir = path.resolve(cwd)
  for (;;) {
    await Promise.all(configNames.map((name) => exists(path.join(dir, name))))
    const parent = path.dirname(dir)
    if (parent === dir) break
    dir = parent
  }
  await Promise.all(configNames.map((name) => exists(path.join(configDir, name))))
  return [...new Set(found)]
}

async function isWritable(dir: string) {
  const probe = path.join(dir, `.doctor-${process.pid}-${Date.now()}`)
  try {
    await writeFile(probe, "")
    await unlink(probe)
    return true
  } catch {
    return false
  }
}

async function reachable(host: string, fetcher: (url: string) => Promise<Response>) {
  return fetcher(host).then(
    (response) => response.status < 500,
    () => false,
  )
}

/**
 * What is wrong with the session database, or undefined. Reads only the file's header: a check of all pages takes
 * minutes with a long history. It finds a file that was cut off (full disk, power loss, partial copy) or replaced.
 */
async function databaseDamage(file: string) {
  if (file === ":memory:") return
  const handle = await open(file, "r").catch((error: NodeJS.ErrnoException) => error)
  if (handle instanceof Error) return handle.code === "ENOENT" ? undefined : `cannot be read (${handle.code})`
  try {
    const { size } = await handle.stat()
    // A new database is empty until the first write reaches it.
    if (size === 0) return
    const header = Buffer.alloc(100)
    const { bytesRead } = await handle.read(header, 0, header.length, 0)
    if (bytesRead < header.length || header.toString("latin1", 0, 16) !== "SQLite format 3\0") return "not a database"
    // See https://www.sqlite.org/fileformat.html: page size at 16 (1 means 65536), number of pages at 28.
    const pageSize = header.readUInt16BE(16) === 1 ? 65536 : header.readUInt16BE(16)
    const expected = pageSize * header.readUInt32BE(28)
    if (size < expected) return `damaged: ${size} of ${expected} bytes are there`
  } finally {
    await handle.close()
  }
}

// Each check is independent and reports a status; only "problem" makes the report fail.
export async function runDoctor(input: DoctorInput): Promise<DoctorReport> {
  const cwd = input.cwd ?? process.cwd()
  const env = input.env ?? process.env
  const platform = input.platform ?? process.platform
  const which = input.command ?? ((name: string) => findProgram(name))
  const checks: DoctorCheck[] = []
  const add = (name: string, status: DoctorStatus, detail: string, checkPath?: string) =>
    checks.push({ name, status, detail, ...(checkPath ? { path: checkPath } : {}) })

  add("version", YUKIOSHI_VERSION ? "ok" : "problem", YUKIOSHI_VERSION || "version is unavailable")
  const executable = input.executable ?? process.execPath
  const installMethod =
    input.installationMethod ??
    (executable.includes(path.join(".yukioshi", "bin")) || executable.includes(path.join(".local", "bin"))
      ? "curl"
      : (env.npm_config_user_agent?.split("/")[0] ?? "unknown"))
  // Running a binary from another folder (a copy, a build, a package manager) is a valid setup, and the checks below
  // still tell whether it works, so an unknown install method is a hint about updates rather than a failure.
  add(
    "install method",
    installMethod === "unknown" ? "hint" : "ok",
    installMethod === "unknown"
      ? "unknown: the program is not running from the curl install folder or an npm install; updates must be done by the way it was installed"
      : installMethod,
  )
  // The user's container setting is read from the global config only (a project cannot set it).
  const globalSettings = await globalShellSettings(input.paths.config)
  const enginePath = globalSettings.vm && globalSettings.vm.engine !== "off" ? which(globalSettings.vm.engine) : null
  checks.push(...backendChecks(input.backend ?? null, { vm: globalSettings.vm, enginePath: enginePath ?? null }))

  const configs = await findConfigFiles(cwd, input.paths.config)
  const settings = await Promise.all(configs.map(readSettings))
  const broken = settings.filter((file) => file.error !== undefined)
  // A settings file is optional: a fresh install has none and runs on defaults.
  if (!broken.length)
    add(
      "config files",
      "ok",
      configs.length ? `${configs.length} found` : "none found (optional; defaults are used)",
      configs[0],
    )
  for (const file of broken)
    add("config files", "problem", `ignored, ${file.error}; fix the file and run doctor again`, file.path)

  for (const file of settings.filter((item) => item.error === undefined))
    for (const note of skippedSettings(file.value)) add("settings", "hint", note, file.path)

  const keyNames = Object.keys(env).filter((name) => providerEnvNames.has(name) && Boolean(env[name]?.trim()))
  let configured = keyNames.length > 0
  for (const file of configs) {
    const text = await readFile(file, "utf8").catch(() => undefined)
    if (text !== undefined && configHasProviderKey(text)) configured = true
  }
  add(
    "provider keys",
    configured ? "ok" : "hint",
    configured
      ? `${keyNames.length || 1} provider key(s) present`
      : "no provider key in environment or config yet; run `yukioshi providers login` to add one (a login is not checked here)",
  )

  for (const tool of ["git", "rg"]) {
    const found = which(tool)
    add(tool, found ? "ok" : "problem", found ? "available" : "not found", found ?? undefined)
  }

  if (platform === process.platform) {
    const { sandbox, backend } = globalSettings
    const remote = backend === "docker" || backend === "ssh"
    const state = await Effect.runPromise(ShellSandbox.state({ directory: cwd, worktree: cwd }, sandbox, remote))
    const refused = await Effect.runPromise(ShellSandbox.commandRefusal(state, backend))
    if (refused) add("sandbox", "problem", `shell commands are refused: ${refused}`)
    else add("sandbox", state.kind === "unavailable" ? "problem" : "ok", describeSandbox(state))
  } else {
    add("sandbox", "skipped", `not checked: the sandbox runs on ${process.platform}, not on ${platform}`)
  }

  if (platform === "linux" && platform === process.platform) {
    const bwrap = which("bwrap")
    const probe = bwrap ? await nestingProbe(bwrap) : { single: false, nested: false }
    const check = nestingCheck({ bwrap: Boolean(bwrap), ...probe })
    add(check.name, check.status, check.detail, bwrap ?? undefined)
  }

  const clipboardTool =
    platform === "win32"
      ? windowsSystemProgram("clip.exe", { platform })
      : platform === "darwin"
        ? "pbcopy"
        : which("wl-copy")
          ? "wl-copy"
          : "xclip"
  const clipboard = which(clipboardTool)
  add("clipboard", clipboard ? "ok" : "problem", clipboard ? "available" : "not found", clipboard ?? undefined)

  const stateWritable = await isWritable(input.paths.state)
  add(
    "writable state",
    stateWritable ? "ok" : "problem",
    stateWritable ? "writable" : "not writable",
    input.paths.state,
  )

  if (input.paths.database) {
    const damage = await databaseDamage(input.paths.database)
    add(
      "database",
      damage ? "problem" : "ok",
      damage
        ? `${damage}; put back a copy of the file if you have one, or move it away to start with an empty history`
        : "readable",
      input.paths.database,
    )
  }

  if (input.network) {
    const fetcher = input.fetch ?? ((url: string) => fetch(url, { method: "HEAD" }))
    const hosts = [...new Set(keyNames.map((name) => providerHosts[name]).filter(Boolean))]
    if (!hosts.length) add("network", "skipped", "no known provider host")
    for (const host of hosts) add("network", (await reachable(host, fetcher)) ? "ok" : "problem", host)
  }
  return { version: YUKIOSHI_VERSION, ok: checks.every((check) => check.status !== "problem"), checks }
}
