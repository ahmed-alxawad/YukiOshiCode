import { spawn } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, renameSync, writeFileSync } from "node:fs"
import path from "node:path"
import { Effect, PlatformError } from "effect"
import type { Backend, Launch } from "./backend"
import { matches } from "./path"
import type { Profile } from "./profile"

/**
 * Runs commands through yukioshi-sandbox-windows (crates/windows-sandbox), which limits writing and
 * nothing else. Whatever else a profile asks for is refused here.
 *
 * The helper labels the writable folders. While YukiOshi runs, a second copy of the helper holds
 * those labels, so that another session cannot remove them. It removes them when its standard input
 * closes, which also happens when YukiOshi is killed.
 */

const HELPER = "yukioshi-sandbox-windows.exe"
// Labelling walks the whole folder, which takes minutes in a very large one.
const HOLD_TIMEOUT_MS = 10 * 60_000

// Beside the program only, never searched for: whoever chooses this program chooses the limit.
function installedHelper() {
  return process.env.YUKIOSHI_SANDBOX_WINDOWS_PATH ?? path.join(path.dirname(process.execPath), HELPER)
}

// Below the helper's own state folder, which it never lets a command write to.
function settingsFolder() {
  const local = process.env.LOCALAPPDATA
  if (!local) throw new Error("LOCALAPPDATA is not set")
  return path.join(local, "YukiOshi", "sandbox", "settings")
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
  const shell = typeof launch.shell === "string" ? launch.shell : (process.env.ComSpec ?? "cmd.exe")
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
    const child = spawn(helper, ["--settings", file, "--hold"], { detached: true, windowsHide: true })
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

export function windows(options: { helper?: () => string; settings?: () => string } = {}): Backend {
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
      existsSync(helper())
        ? { available: true }
        : { available: false, reason: `${helper()} is missing; reinstall YukiOshi Code` },
    // The helper refuses a writable folder that is reached through a link, so paths stay as given.
    probe: (shell) => ({
      command: "exit 0",
      args: [],
      shell: shell ?? process.env.ComSpec ?? "cmd.exe",
      environment: process.env,
    }),
    prepare: (profile, launch) =>
      Effect.gen(function* () {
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
          // The helper finds its state through this, whatever a plugin put into the command's environment.
          environment: { ...launch.environment, LOCALAPPDATA: process.env.LOCALAPPDATA },
          shell: false,
        }
      }),
  }
}

/** Removes the labels that a killed session or a power cut left behind. Sessions still running keep theirs. */
export function releaseLeftovers(helper = installedHelper()) {
  if (process.platform !== "win32" || !existsSync(helper)) return
  const child = spawn(helper, ["--release"], { detached: true, windowsHide: true, stdio: "ignore" })
  child.on("error", (error) => console.warn(`yukioshi: could not clean up after the sandbox: ${error.message}`))
  child.unref()
}
