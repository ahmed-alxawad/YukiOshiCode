export * as ShellSandbox from "./shell-sandbox"

/**
 * The sandbox policy of shell commands for this application, shared by both shell tools: what
 * YukiOshi Code's own folders allow, and when the sandbox is on.
 */
import { readdirSync } from "fs"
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
): Sandbox.Profile {
  const project =
    instance.directory === instance.worktree || instance.worktree === "/"
      ? [instance.directory]
      : [instance.worktree, instance.directory]

  const extra = (cfg?.writablePaths ?? []).map((entry) => resolveWritablePath(entry, project[0]))
  const own = [
    Global.Path.data,
    Global.Path.cache,
    Global.Path.config,
    Global.Path.state,
    Global.Path.bin,
    Global.Path.log,
    Global.Path.repos,
  ]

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
    checkouts: [...extra, Global.Path.repos, path.join(Global.Path.data, "worktree")],
    writable: [...own, ...extra],
    protected: locked,
    temporary: Global.Path.tmp,
    home: Global.Path.home,
    data: Global.Path.data,
    cache: Global.Path.cache,
    network: cfg?.network ?? "allow",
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
): Effect.Effect<State> {
  return Effect.gen(function* () {
    if (cfg?.enabled === false) return { kind: "off" as const }
    if (cfg?.enabled === true)
      return { kind: "on" as const, profile: profile(instance, cfg), required: true }
    // Read at call time: the test setup of this repository turns the default off with it.
    if (remote || process.env["YUKIOSHI_SANDBOX_DEFAULT"] === "off") return { kind: "off" as const }
    const reason = yield* Effect.suspend(() => {
      if (process.platform === "win32") return Effect.succeed("Windows has no OS sandbox")
      const key = JSON.stringify([instance.directory, instance.worktree, cfg])
      if (probes.has(key)) return Effect.succeed(probes.get(key))
      return Effect.suspend(() => Sandbox.startFailure(profile(instance, cfg))).pipe(
        Effect.catchDefect((defect) => Effect.succeed(defect instanceof Error ? defect.message : String(defect))),
        Effect.tap((failure) => Effect.sync(() => probes.set(key, failure))),
      )
    })
    if (reason) return { kind: "unavailable" as const, reason, notice: Sandbox.unavailableNotice(reason) }
    return { kind: "on" as const, profile: profile(instance, cfg), required: false }
  })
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
