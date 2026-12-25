export * as ShellSandbox from "./shell-sandbox"

/**
 * The sandbox policy of shell commands for this application, shared by both shell tools: what
 * YukiOshi Code's own folders allow, and when the sandbox is on.
 */
import { mkdirSync } from "fs"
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

  const extra = (cfg?.writablePaths ?? []).map((entry) => resolvePath(entry, project[0]))
  // The folders inside YukiOshi's own that commands and tools do write into. They are not read at start.
  const open = [Global.Path.log, Global.Path.repos, ...["worktree", "plans"].map((name) => path.join(Global.Path.data, name))]
  for (const folder of open) mkdirSync(folder, { recursive: true })

  const inside = (root: string, target: string) => {
    const relative = path.relative(root, target)
    return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
  }
  // Read as global settings from the home folder. Where a command could create one, it is created first.
  const homeFolders = [".yukioshi", ".opencode"].map((name) => path.join(Global.Path.home, name))
  for (const folder of homeFolders)
    if (project.some((root) => inside(root, folder))) mkdirSync(folder, { recursive: true })

  // YukiOshi's settings, trust and approval records, credentials, database, plugins and downloaded programs
  // are read by YukiOshi outside the sandbox. A command that could change them would outlive the sandbox
  // (turn it off, trust a repository, pre-approve actions, replace a program). The folders are read-only as
  // a whole, so that names which do not exist yet are covered, unless the user lists them in writablePaths
  // or the project itself lives there.
  const locked = [
    Global.Path.config,
    Global.Path.state,
    Global.Path.data,
    Global.Path.cache,
    Global.Path.bin,
    ...homeFolders,
    // Named too: they stay read-only also when the project is the data folder itself.
    ...["auth.json", "mcp-auth.json", "secrets", "agents"].map((name) => path.join(Global.Path.data, name)),
  ]
    .filter((value) => !project.some((root) => inside(value, root) && !open.some((folder) => inside(folder, root))))
    .filter((value) => !extra.some((root) => inside(root, value)))

  return Sandbox.shellProfile({
    project,
    checkouts: [...extra, Global.Path.repos, path.join(Global.Path.data, "worktree")],
    writable: [...open, ...extra],
    protected: locked,
    reopen: [...open, ...extra],
    temporary: Global.Path.tmp,
    home: Global.Path.home,
    data: Global.Path.data,
    cache: Global.Path.cache,
    readable: (cfg?.readablePaths ?? []).map((entry) => resolvePath(entry, project[0])),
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

/** Expands a leading `~` to the home directory and resolves relative entries against the project root. */
function resolvePath(entry: string, root: string) {
  if (entry === "~") return Global.Path.home
  if (entry.startsWith("~/") || entry.startsWith("~\\")) return path.join(Global.Path.home, entry.slice(2))
  return path.resolve(root, entry)
}
