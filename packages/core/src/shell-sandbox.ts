export * as ShellSandbox from "./shell-sandbox"

/**
 * The sandbox policy of shell commands for this application, shared by both shell tools: what
 * YukiOshi Code's own folders allow, and when the sandbox is on.
 */
import { existsSync, readdirSync, writeFileSync } from "fs"
import path from "path"
import * as Sandbox from "@yukioshi/sandbox"
import { Effect } from "effect"
import { Global } from "./global"
import type { ConfigSandboxV1 } from "./v1/config/sandbox"

export type Folders = { readonly directory: string; readonly worktree: string }

/**
 * Build the static `Sandbox.Profile` for the given instance and config.
 *
 * This is the same profile that `shell.ts` passes to `Sandbox.run()` and
 * `Sandbox.prepareCommand()`.  `write.ts` and `edit.ts` use it to check a
 * resolved filepath against `profile.filesystem.allowWrite` via
 * `Sandbox.assertWrite()` **before** the actual `fs.writeWithDirs()` call.
 *
 * Non-git projects set `worktree` to `"/"` (see `project/instance-context.ts`).
 * Widening the writable root to `"/"` in that case would make everything on
 * disk writable — use `directory` alone instead.
 */
export function profile(
  instance: Folders,
  cfg: ConfigSandboxV1.Info | undefined,
  platform: NodeJS.Platform = process.platform,
): Sandbox.Profile {
  const project =
    instance.directory === instance.worktree || instance.worktree === "/"
      ? [instance.directory]
      : [instance.worktree, instance.directory]

  const extra = (cfg?.writablePaths ?? []).map((entry) => resolveWritablePath(entry, project[0]))
  // Windows cannot keep anything back inside a writable folder, so there the folders that hold
  // settings, approvals, credentials and programs are not writable at all.
  const checkouts = path.join(Global.Path.data, "worktree")
  const all = [
    Global.Path.data,
    Global.Path.cache,
    Global.Path.config,
    Global.Path.state,
    Global.Path.bin,
    Global.Path.log,
    Global.Path.repos,
  ]
  const own = platform === "win32" ? [Global.Path.repos, checkouts].filter((folder) => existsSync(folder)) : all

  // YukiOshi's own settings, trust and approval records, credentials and installed programs are read by
  // YukiOshi outside the sandbox. A command that could rewrite them would outlive the sandbox (turn it off,
  // trust a repository, pre-approve actions, replace a binary), so they stay read-only unless the user lists
  // them in writablePaths or the project itself lives there.
  const inside = (root: string, target: string) => {
    const relative = path.relative(root, target)
    return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
  }
  const locked = [Global.Path.config, Global.Path.state, Global.Path.bin, ...protectedData()]
    .filter((value) => !project.some((root) => inside(value, root)))
    .filter((value) => !extra.some((root) => inside(root, value) || inside(value, root)))

  return Sandbox.shellProfile({
    project,
    checkouts: [...extra, Global.Path.repos, checkouts],
    writable: [...own, ...extra],
    protected: locked,
    temporary: Global.Path.tmp,
    home: Global.Path.home,
    data: Global.Path.data,
    network: cfg?.network ?? "allow",
    platform,
  })
}

export type State =
  /** `required` is the user's own `enabled: true`: the command is refused if the sandbox cannot run. */
  | { readonly kind: "on"; readonly profile: Sandbox.Profile; readonly required: boolean }
  | { readonly kind: "off" }
  | { readonly kind: "unavailable"; readonly reason: string; readonly notice: string }

// Starting a sandbox to find out whether it works costs time, so it is done once for each project.
const probes = new Map<string, string | undefined>()

/**
 * What happens to the shell commands of this project. Without a setting the sandbox is on wherever it
 * can really be started. `remote` is a docker or ssh shell backend: the OS sandbox confines local
 * processes only, so it is not turned on for those unless the user asks for it.
 */
export function state(
  instance: Folders,
  cfg: ConfigSandboxV1.Info | undefined,
  remote = false,
  shell?: string,
  platform: NodeJS.Platform = process.platform,
): Effect.Effect<State> {
  return Effect.gen(function* () {
    if (cfg?.enabled === false) return { kind: "off" as const }
    if (cfg?.enabled === true)
      return { kind: "on" as const, profile: profile(instance, cfg, platform), required: true }
    // Read at call time: the test setup of this repository turns the default off with it.
    if (remote || process.env["YUKIOSHI_SANDBOX_DEFAULT"] === "off") return { kind: "off" as const }
    // The Windows sandbox cannot block the network. Running without any sandbox instead would give
    // the user less than they asked for, so the command is refused.
    if (platform === "win32" && cfg?.network === "deny")
      return { kind: "on" as const, profile: profile(instance, cfg, platform), required: true }
    const reason = yield* Effect.suspend(() => {
      // Windows is probed with the shell itself: Git Bash, for one, may not start in the sandbox.
      const used = platform === "win32" ? shell : undefined
      const key = JSON.stringify([instance.directory, instance.worktree, cfg, used])
      if (probes.has(key)) return Effect.succeed(probes.get(key))
      return Effect.suspend(() => Sandbox.startFailure(profile(instance, cfg, platform), undefined, used)).pipe(
        Effect.catchDefect((defect) => Effect.succeed(defect instanceof Error ? defect.message : String(defect))),
        Effect.tap((failure) => Effect.sync(() => probes.set(key, failure))),
      )
    })
    if (!reason) return { kind: "on" as const, profile: profile(instance, cfg, platform), required: false }
    const msys = platform === "win32" && shell && /^(ba)?sh$/i.test(path.win32.parse(shell).name)
    const told = msys
      ? `Git Bash does not start in it while another Git Bash runs, so set "shell" to "pwsh" or "powershell"; ${reason}`
      : reason
    return { kind: "unavailable" as const, reason, notice: Sandbox.unavailableNotice(told) }
  })
}

/**
 * What the user is told the first time commands run in the Windows sandbox, and never again. The
 * mark is in the state folder, which commands cannot write.
 */
export function windowsNotice(platform: NodeJS.Platform = process.platform) {
  if (platform !== "win32") return undefined
  try {
    writeFileSync(path.join(Global.Path.state, "windows-sandbox-notice"), "", { flag: "wx" })
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return undefined
    // Better said twice than never.
    console.warn(`yukioshi: could not remember that the sandbox notice was shown: ${String(error)}`)
  }
  return Sandbox.WINDOWS_NOTICE
}

const dataWritable = new Set(["log", "repos", "worktree"])

// Credentials, approvals and the session database live in the data directory. Known names are listed even
// when absent so the file tools refuse them; whatever else is there today is protected too.
function protectedData() {
  const known = ["auth.json", "mcp-auth.json", "secrets", "agents"]
  const present = (() => {
    try {
      return readdirSync(Global.Path.data).filter((name) => !dataWritable.has(name))
    } catch {
      return []
    }
  })()
  return [...new Set([...known, ...present])].map((name) => path.join(Global.Path.data, name))
}

/** Expands a leading `~` to the home directory and resolves relative entries against the project root. */
function resolveWritablePath(entry: string, root: string) {
  if (entry === "~") return Global.Path.home
  if (entry.startsWith("~/") || entry.startsWith("~\\")) return path.join(Global.Path.home, entry.slice(2))
  return path.resolve(root, entry)
}
