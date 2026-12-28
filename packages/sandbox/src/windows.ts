import { spawn } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, lstatSync, mkdirSync, renameSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect, PlatformError } from "effect"
import { appContainerPlan, findProgram, startInFolder, type EntryKind } from "./appcontainer"
import type { Backend, Launch } from "./backend"
import { embeddedHelper } from "./embedded-helper"
import { gitProtection } from "./git"
import { matches } from "./path"
import type { Profile } from "./profile"
import { hostEnvironment } from "./host-env"

// cmd.exe in the Windows folder, not ComSpec: a bare name is searched in the current folder first, and ComSpec is set by
// whatever launched the process. The sandbox package has no util dependency to ask the kernel for the folder.
const SYSTEM_CMD = "C:\\Windows\\System32\\cmd.exe"

/**
 * Runs commands through yukioshi-sandbox-windows (crates/windows-sandbox), which limits writing and
 * nothing else. Whatever else a profile asks for is refused here.
 *
 * The helper labels the writable folders. While YukiOshi runs, a second copy of the helper holds
 * those labels, so that another session cannot remove them. It removes them when its standard input
 * closes, which also happens when YukiOshi is killed.
 *
 * With `"sandbox": { "windows": "appcontainer" }` the same program runs the command in an AppContainer instead
 * (see appcontainer.ts). A command it cannot run that way is refused; it never runs at low integrity instead.
 */

const HELPER = "yukioshi-sandbox-windows.exe"
// Labelling walks the whole folder, which takes minutes in a very large one.
const HOLD_TIMEOUT_MS = 10 * 60_000

// Beside the program, else the copy inside it; never searched for: whoever chooses this program chooses the limit.
export function installedHelper(env: NodeJS.ProcessEnv = process.env, execPath: string = process.execPath) {
  if (env.YUKIOSHI_SANDBOX_WINDOWS_PATH) return env.YUKIOSHI_SANDBOX_WINDOWS_PATH
  const beside = path.join(path.dirname(execPath), HELPER)
  return existsSync(beside) ? beside : (embeddedHelper()?.path ?? beside)
}

// The copy inside the program is checked before every use and unpacked when it is first needed.
function unpack(helper: string) {
  const embedded = embeddedHelper()
  if (embedded?.path === helper) embedded.install()
}

// Below the helper's own state folder, which it never lets a command write to.
function settingsFolder() {
  const local = process.env.LOCALAPPDATA
  if (!local) throw new Error("LOCALAPPDATA is not set")
  return path.join(local, "YukiOshi", "sandbox", "settings")
}

// Where the AppContainer launcher keeps the record of what it granted.
function containerState() {
  return path.join(path.dirname(settingsFolder()), "appcontainer")
}

function entryKind(target: string): EntryKind {
  try {
    const info = lstatSync(target)
    return info.isSymbolicLink() ? "link" : info.isDirectory() ? "folder" : "file"
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code
    if (code === "ENOENT" || code === "ENOTDIR") return undefined
    // What cannot be looked at cannot be judged, so the command is refused.
    throw error
  }
}

/** The arguments of the helper that run one command in an AppContainer. */
function contained(profile: Profile, launch: Launch, helper: string, state: string, home: string) {
  const files = profile.filesystem
  const search = (process.env.PATH ?? process.env.Path ?? "").split(";").filter(Boolean)
  const writable = (files.givenWrite ?? files.allowWrite).map((rule) => rule.path)
  const git = files.git ? gitProtection(files.git.roots, files.git.home) : undefined
  const [name, ...args] = argv(launch)
  const program = findProgram(name!, search, entryKind)
  mkdirSync(state, { recursive: true })
  const cwd = launch.cwd ?? writable[0]!
  const plan = appContainerPlan({
    program,
    cwd,
    state,
    launcher: helper,
    home,
    network: profile.network.mode,
    writable: [...writable, ...(git?.writable ?? [])],
    readonly: [...files.denyWrite.map((rule) => rule.path), ...(git?.readonly ?? [])],
    hidden: [...(files.denyRead ?? [])],
    readable: profile.readable ?? [],
    search,
    kind: entryKind,
  })
  return ["--plan", JSON.stringify(plan), "--", program, ...startInFolder(program, args, cwd)]
}

function refusal(profile: Profile) {
  const way = ' Remove that setting, or set "sandbox": { "enabled": false } to run commands without the sandbox.'
  if (profile.network.mode !== "allow")
    return `"network": "${profile.network.mode}" cannot be enforced on Windows, where the sandbox limits writing only.${way}`
  if (profile.filesystem.denyRead?.length)
    return "The Windows sandbox cannot hide folders or files, so it does not run a command that needs that."
  const kept = profile.filesystem.denyWrite.find((denied) =>
    profile.filesystem.allowWrite.some((rule) => matches(rule, denied.path, "win32")),
  )
  if (kept) return `The Windows sandbox cannot keep ${kept.path} read-only inside a writable folder.`
  return undefined
}

function argv(launch: Launch) {
  if (!launch.shell) return [launch.command, ...launch.args]
  const shell = typeof launch.shell === "string" ? launch.shell : SYSTEM_CMD
  const script = [launch.command, ...launch.args].join(" ")
  const name = path.win32.parse(shell).name.toLowerCase()
  if (name === "cmd") return [shell, "/c", script]
  if (name === "pwsh" || name === "powershell") return [shell, "-NoProfile", "-NonInteractive", "-Command", script]
  return [shell, "-c", script]
}

/** Writes the settings and starts the process that holds the folders for as long as this one runs. */
function hold(helper: string, folder: string, writable: ReadonlyArray<string>, ended: () => void) {
  const json = JSON.stringify({ writable, hidden: [], network: "allow" })
  const file = path.join(folder, `${createHash("sha256").update(json).digest("hex").slice(0, 32)}.json`)
  mkdirSync(folder, { recursive: true })
  // Another session may be reading a file of this name, so it appears complete or not at all.
  if (!existsSync(file)) {
    writeFileSync(`${file}.${process.pid}`, json)
    renameSync(`${file}.${process.pid}`, file)
  }
  return new Promise<string>((resolve, reject) => {
    // Detached: it has to outlive this process long enough to remove the labels.
    const child = spawn(helper, ["--settings", file, "--hold"], {
      detached: true,
      env: hostEnvironment(),
      windowsHide: true,
    })
    let output = ""
    let errors = ""
    const fail = (reason: string) => {
      clearTimeout(timer)
      child.kill()
      ended()
      reject(new Error(`cannot hold the writable folders: ${reason}`))
    }
    const timer = setTimeout(() => fail("no answer from the sandbox program"), HOLD_TIMEOUT_MS)
    child.stderr.on("data", (chunk) => (errors = (errors + chunk).slice(-2000)))
    child.on("error", (error) => fail(error.message))
    child.on("exit", ended)
    child.on("close", (code) => fail(errors.trim() || `the sandbox program ended with status ${code}`))
    child.stdout.on("data", (chunk) => {
      output += chunk
      if (!output.includes("held")) return
      clearTimeout(timer)
      child.removeAllListeners("close")
      // Nothing here may keep this process alive: its end is what ends the hold.
      child.unref()
      // Bun does not give every pipe an unref.
      for (const stream of [child.stdin, child.stdout, child.stderr]) (stream as { unref?: () => void }).unref?.()
      resolve(file)
    })
  })
}

export function windows(
  options: { helper?: () => string; settings?: () => string; state?: () => string; home?: () => string } = {},
): Backend {
  const helper = options.helper ?? installedHelper
  // The folders are chosen once per session: choosing again for each command could follow a link
  // that a command has made in the meantime.
  const sessions = new Map<string, Promise<string>>()

  const session = (profile: Profile) => {
    // Not the resolved paths: where one has become a link, the helper has to see that and refuse it.
    const requested = (profile.filesystem.givenWrite ?? profile.filesystem.allowWrite).map((rule) => rule.path)
    const key = JSON.stringify(requested)
    const existing = sessions.get(key)
    if (existing) return existing
    const started = Promise.resolve().then(() =>
      hold(helper(), (options.settings ?? settingsFolder)(), requested.filter((item) => existsSync(item)), () => {
        if (sessions.get(key) === started) sessions.delete(key)
      }),
    )
    sessions.set(key, started)
    return started
  }

  const failure = (launch: Launch, description: string) =>
    PlatformError.systemError({
      _tag: "PermissionDenied",
      module: "Sandbox",
      method: "prepare",
      pathOrDescriptor: launch.command,
      description,
    })

  return {
    support: () =>
      existsSync(helper()) || embeddedHelper()?.path === helper()
        ? { available: true }
        : { available: false, reason: `${helper()} is missing; reinstall YukiOshi Code` },
    // Granting a large project takes long, so the trial start of an AppContainer opens the temporary folder only.
    probeProfile: (profile) => {
      const temporary = profile.filesystem.temporaryDirectory
      if (profile.windows !== "appcontainer" || !temporary) return profile
      const writable = [{ path: temporary, kind: "subtree" as const }]
      return { ...profile, filesystem: { allowWrite: writable, denyWrite: [], denyNames: [] } }
    },
    // The helper refuses a writable folder that is reached through a link, so paths stay as given.
    probe: (shell) => ({
      command: "exit 0",
      args: [],
      shell: shell ?? SYSTEM_CMD,
      environment: process.env,
    }),
    prepare: (profile, launch) =>
      Effect.gen(function* () {
        // Both ways of running a command start the same program, so it is unpacked for both.
        yield* Effect.try({
          try: () => unpack(helper()),
          catch: (error) => failure(launch, error instanceof Error ? error.message : String(error)),
        })
        // The helper finds its state through this, whatever a plugin put into the command's environment.
        const environment = { ...launch.environment, LOCALAPPDATA: process.env.LOCALAPPDATA }
        if (profile.windows === "appcontainer") {
          const args = yield* Effect.try({
            try: () =>
              contained(profile, launch, helper(), (options.state ?? containerState)(), (options.home ?? os.homedir)()),
            catch: (error) => failure(launch, error instanceof Error ? error.message : String(error)),
          })
          return { command: helper(), args, cwd: launch.cwd, environment, shell: false }
        }
        const reason = refusal(profile)
        if (reason) return yield* Effect.fail(failure(launch, reason))
        const settings = yield* Effect.tryPromise({
          try: () => session(profile),
          catch: (error) => failure(launch, error instanceof Error ? error.message : String(error)),
        })
        return {
          command: helper(),
          args: ["--settings", settings, "--", ...argv(launch)],
          cwd: launch.cwd,
          environment,
          shell: false,
        }
      }),
  }
}

/** Removes the labels that a killed session or a power cut left behind. Sessions still running keep theirs. */
export function releaseLeftovers(helper = installedHelper()) {
  if (process.platform !== "win32" || !existsSync(helper)) return
  // Unpacked earlier or not at all: the start of the program unpacks nothing, and runs no unchecked copy.
  const embedded = embeddedHelper()
  if (embedded?.path === helper && !embedded.intact()) return
  const run = (args: string[]) => {
    const child = spawn(helper, args, { detached: true, env: hostEnvironment(), windowsHide: true, stdio: "ignore" })
    child.on("error", (error) => console.warn(`yukioshi: could not clean up after the sandbox: ${error.message}`))
    child.unref()
  }
  run(["--release"])
  // The entries an AppContainer command left in access lists when it was killed.
  const local = process.env.LOCALAPPDATA
  if (local && existsSync(containerState())) run(["--sweep", containerState()])
}
