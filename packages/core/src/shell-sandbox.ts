/**
 * The sandbox policy of shell commands for this application, shared by both shell tools: what
 * YukiOshi Code's own folders allow, and when the sandbox is on.
 */
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "fs"
import path from "path"
import * as Sandbox from "@yukioshi/sandbox"
import type { ConfigSandbox } from "@yukioshi/schema/config/sandbox"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"

/**
 * `server` are the folders of the local server that hold its login. The caller that runs commands passes the
 * ones of its own Global service, so that they are hidden whatever the paths of the process are.
 */
export type Folders = {
  readonly directory: string
  readonly worktree: string
  readonly server?: ReadonlyArray<string> | undefined
}
export type Settings = ConfigSandbox.Info | undefined

/** Removes what a killed session or a power cut left behind by the Windows sandbox. Does nothing elsewhere. */
export const releaseLeftovers = () => Sandbox.releaseLeftovers()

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
  cfg: ConfigSandbox.Info | undefined,
  platform: NodeJS.Platform = process.platform,
): Sandbox.Profile {
  const project =
    instance.directory === instance.worktree || instance.worktree === "/"
      ? [instance.directory]
      : [instance.worktree, instance.directory]

  const root = project[0] ?? instance.directory
  const extra = (cfg?.writablePaths ?? []).map((entry) => resolvePath(entry, root))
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

  // Windows cannot keep anything back inside a writable folder, so only the checkouts stay writable there.
  const checkouts = path.join(Global.Path.data, "worktree")
  const own = platform === "win32" ? [Global.Path.repos, checkouts].filter((folder) => existsSync(folder)) : open

  return Sandbox.shellProfile({
    project,
    checkouts: [...extra, Global.Path.repos, checkouts],
    writable: [...own, ...extra],
    protected: locked,
    reopen: [...open, ...extra],
    temporary: Global.Path.tmp,
    home: Global.Path.home,
    data: Global.Path.data,
    // Settings folders in the home folder can hold inline keys; they are hidden from reads like the server's own when
    // they exist. A project that lives inside one of them keeps it readable.
    server: [
      ...(instance.server ?? [Global.Path.state, Global.Path.config]),
      ...homeFolders.filter((folder) => existsSync(folder) && !project.some((root) => inside(folder, root))),
    ],
    cache: Global.Path.cache,
    readable: (cfg?.readablePaths ?? []).map((entry) => resolvePath(entry, root)),
    network: cfg?.network ?? "allow",
    windows: cfg?.windows,
    platform,
  })
}

// The registration and the settings of the local server, both of which hold its password.
const SERVER_LOGIN = /^service(-.*)?\.json/

/** `profile` with the files that sign in to the local server hidden: the registration and the settings of the server. */
export function hideServerLogin(profile: Sandbox.Profile, folders: ReadonlyArray<string>): Sandbox.Profile {
  const files = folders.flatMap((folder) =>
    existsSync(folder) ? readdirSync(folder).filter((name) => SERVER_LOGIN.test(name)).map((name) => path.join(folder, name)) : [],
  )
  return {
    ...profile,
    filesystem: { ...profile.filesystem, denyRead: [...(profile.filesystem.denyRead ?? []), ...files] },
  }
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
  cfg: ConfigSandbox.Info | undefined,
  remote = false,
  platform: NodeJS.Platform = process.platform,
): Effect.Effect<State> {
  return Effect.gen(function* () {
    if (cfg?.enabled === false) return { kind: "off" as const }
    // The AppContainer was chosen by name: it is on, and a command it cannot run is refused.
    if (cfg?.enabled === true || (platform === "win32" && cfg?.windows === "appcontainer"))
      return { kind: "on" as const, profile: profile(instance, cfg, platform), required: true }
    // Read at call time: the test setup of this repository turns the default off with it.
    if (remote || process.env["YUKIOSHI_SANDBOX_DEFAULT"] === "off") return { kind: "off" as const }
    // The default Windows sandbox cannot block the network. Running without any sandbox instead would give the user
    // less than they asked for, so the command is refused.
    if (platform === "win32" && cfg?.network === "deny")
      return { kind: "on" as const, profile: profile(instance, cfg, platform), required: true }
    // The default Windows sandbox limits writing only, so it is used only when the user turns it on.
    if (platform === "win32") return { kind: "off" as const }
    const reason = yield* Effect.suspend(() => {
      const key = JSON.stringify([instance.directory, instance.worktree, cfg])
      if (probes.has(key)) return Effect.succeed(probes.get(key))
      return Effect.suspend(() => Sandbox.startFailure(profile(instance, cfg, platform))).pipe(
        Effect.catchDefect((defect) => Effect.succeed(defect instanceof Error ? defect.message : String(defect))),
        Effect.tap((failure) => Effect.sync(() => probes.set(key, failure))),
      )
    })
    if (reason) return { kind: "unavailable" as const, reason, notice: Sandbox.unavailableNotice(reason) }
    return { kind: "on" as const, profile: profile(instance, cfg, platform), required: false }
  })
}

/**
 * What the user is told the first time commands run in the Windows sandbox, and never again. The mark is
 * in the state folder, which commands cannot write.
 */
export function windowsNotice(platform: NodeJS.Platform = process.platform, mode?: string) {
  const contained = mode === "appcontainer"
  if (platform !== "win32") return undefined
  try {
    mkdirSync(Global.Path.state, { recursive: true })
    writeFileSync(path.join(Global.Path.state, contained ? "windows-appcontainer-notice" : "windows-sandbox-notice"), "", { flag: "wx" })
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return undefined
    // Better said twice than never.
    console.warn(`yukioshi: could not remember that the sandbox notice was shown: ${String(error)}`)
  }
  return contained ? Sandbox.APPCONTAINER_NOTICE : Sandbox.WINDOWS_NOTICE
}

/**
 * Why shell commands are refused although the sandbox is "on": the user requires it, and it cannot run or
 * cannot confine the backend. A sandbox that is on by default was started when `state` chose it.
 */
export function commandRefusal(current: State, backend?: string): Effect.Effect<string | undefined> {
  if (current.kind !== "on" || !current.required) return Effect.succeed(undefined)
  if (backend === "ssh") return Effect.succeed("sandbox.enabled cannot be combined with the ssh shell backend")
  return Effect.suspend(() => Sandbox.startFailure(current.profile)).pipe(
    Effect.catchDefect((defect) => Effect.succeed(defect instanceof Error ? defect.message : String(defect))),
  )
}

/**
 * Why a file tool may not write `filepath`, or undefined if it may. Only the user's own `enabled: true` (which a
 * project may turn on too) holds the file tools to the write boundary of shell commands. A sandbox that is on
 * by default leaves them to the permission rules, which the user answered for this write.
 */
export function writeRefusal(instance: Folders, cfg: Settings, filepath: string): Effect.Effect<string | undefined> {
  if (cfg?.enabled !== true) return Effect.succeed(undefined)
  return Effect.suspend(() => {
    const shell = profile(instance, cfg)
    // The file tools have no reason to write into `.git` at all, unlike a shell command that commits.
    const strict = { ...shell, filesystem: { ...shell.filesystem, denyNames: [".git"] } }
    return Sandbox.run(strict, Sandbox.assertWrite(filepath))
  }).pipe(
    Effect.as(undefined),
    Effect.catch((error) => Effect.succeed(`Sandbox denied write access to ${filepath}: ${error.message}`)),
  )
}

/**
 * Merges the sandbox settings of several config files. Settings of the global folder win. A project may
 * only make the sandbox stricter: it can turn it on, close the network and choose the AppContainer, but it cannot turn it off,
 * open the network or add writable folders.
 */
export function tighten(global: Settings, projects: readonly Settings[]): Settings {
  const enabled = projects.some((item) => item?.enabled === true)
  const denied = projects.some((item) => item?.network === "deny")
  const contained = projects.some((item) => item?.windows === "appcontainer")
  const merged = {
    ...global,
    ...(enabled ? { enabled: true } : {}),
    ...(denied ? { network: "deny" as const } : {}),
    ...(contained ? { windows: "appcontainer" as const } : {}),
  }
  return Object.keys(merged).length > 0 ? merged : undefined
}

export type Document = { readonly path?: string; readonly sandbox?: ConfigSandbox.Info }

/**
 * The sandbox settings of the config documents. A document in the global folder is the user's own; every
 * other document (a project file, or config given in the environment) may only tighten the sandbox.
 */
export function fromDocuments(documents: readonly Document[], globalDirectory: string): Settings {
  const own = documents.filter((item) => item.path !== undefined && path.dirname(item.path) === globalDirectory)
  const others = documents.filter((item) => item.path === undefined || path.dirname(item.path) !== globalDirectory)
  const global = Object.assign({}, ...own.map((item) => item.sandbox ?? {}))
  return tighten(Object.keys(global).length > 0 ? global : undefined, others.map((item) => item.sandbox))
}

/** Expands a leading `~` to the home directory and resolves relative entries against the project root. */
function resolvePath(entry: string, root: string) {
  if (entry === "~") return Global.Path.home
  if (entry.startsWith("~/") || entry.startsWith("~\\")) return path.join(Global.Path.home, entry.slice(2))
  return path.resolve(root, entry)
}
