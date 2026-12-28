export * as ShellSelect from "./select.js"

import path from "path"
import { readFile } from "fs/promises"
import { statSync } from "fs"
import { Context, Effect, Layer, Schema } from "effect"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { FSUtil } from "@yukioshi/util/fs-util"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"
import { Global } from "@yukioshi/util/global"
import { Bus } from "../bus.js"
import { State } from "../state.js"
import { isAppExecutionAlias, which } from "../util/which.js"
import { findProgram, pathFolders } from "@yukioshi/util/path-program"

const META: Record<string, { deny?: boolean; login?: boolean; ps?: boolean }> = {
  bash: { login: true },
  dash: { login: true },
  fish: { deny: true, login: true },
  ksh: { login: true },
  nu: { deny: true },
  powershell: { ps: true },
  pwsh: { ps: true },
  sh: { login: true },
  zsh: { login: true },
}

export type Item = {
  path: string
  name: string
  acceptable: boolean
}

export const Options = Schema.Struct({
  gitbash: Schema.optional(Schema.String),
})
export type Options = typeof Options.Type

type Data = {
  shell?: string
}

export type Editor = {
  configure: (shell: string) => void
}

export type ResolveInput = {
  priority: "config" | "compat"
}

export interface Interface extends State.Transformable<Editor> {
  readonly resolve: (input: ResolveInput) => Effect.Effect<string>
  readonly list?: () => Effect.Effect<Item[]>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/ShellSelect") {}

export const Event = {
  /** The configured shell changed, so whatever names the shell can refresh. */
  Updated: Bus.ephemeral({ type: "shell-select.updated", schema: {} }),
}

function stat(file: string) {
  return statSync(file, { throwIfNoEntry: false }) ?? undefined
}

function findExecutable(shell: string, bin?: string) {
  if (process.platform === "win32" && name(shell) === "bash") return findBash(bin)
  return which(shell, undefined, bin)
}

/**
 * Whether this `bash` is the launcher of the Windows Subsystem for Linux (in System32, or the Store alias in
 * WindowsApps). It runs commands inside a Linux distribution, not on this machine, so it is never taken for Git Bash.
 */
export function wslLauncher(file: string) {
  return /[\\/](system32|syswow64|sysnative|windowsapps)[\\/]bash(\.exe)?$/i.test(file)
}

function findBash(bin?: string) {
  const folders = [...pathFolders(), ...(bin ? [bin] : [])].filter(
    (folder) => !wslLauncher(path.win32.join(folder, "bash.exe")),
  )
  return findProgram("bash", { env: { PATH: folders.join(";"), PATHEXT: process.env.PATHEXT } })
}

/**
 * Where `bash.exe` of a Git for Windows can be, given its `git.exe`: `cmd` and `bin` sit directly in the installation,
 * while `usr\bin`, `mingw64\bin` and the other toolchain folders are one level deeper.
 */
export function gitBashCandidates(git: string) {
  const folder = path.win32.dirname(git)
  const parent = path.win32.dirname(folder)
  const nested = /^(usr|mingw32|mingw64|clangarm64|ucrt64|clang64)$/i.test(path.win32.basename(parent))
  return [path.win32.join(nested ? path.win32.dirname(parent) : parent, "bin", "bash.exe")]
}

function full(file: string, options?: Options, bin?: string) {
  if (process.platform !== "win32") return file
  const shell = FSUtil.windowsPath(file)
  if (path.win32.dirname(shell) !== ".") {
    if (shell.startsWith("/") && name(shell) === "bash") return gitbash(options, bin) || shell
    return shell
  }
  if (name(shell) === "bash") return gitbash(options, bin) || findExecutable(shell, bin) || shell
  return findExecutable(shell, bin) || shell
}

function meta(file: string) {
  return META[name(file)]
}

function compatible(file: string) {
  return meta(file)?.deny !== true
}

function rooted(file: string) {
  return path.isAbsolute(FSUtil.windowsPath(file))
}

function executable(file: string, options?: Options, bin?: string) {
  const shell = full(file, options, bin)
  if (rooted(shell)) {
    // Check the alias first: stat throws EACCES for it.
    if (isAppExecutionAlias(shell) || stat(shell)?.isFile()) return shell
    return
  }
  return findExecutable(shell, bin) ?? undefined
}

function win(options?: Options, bin?: string) {
  return Array.from(
    new Set(
      [
        findExecutable("pwsh", bin),
        findExecutable("powershell", bin),
        gitbash(options, bin),
        windowsSystemProgram("cmd.exe"),
      ]
        .filter((item): item is string => Boolean(item))
        .map((file) => full(file, options, bin)),
    ),
  )
}

async function unix() {
  const text = await readFile("/etc/shells", "utf8").catch(() => "")
  if (text) return Array.from(new Set(text.split("\n").filter((line) => line.trim() && !line.startsWith("#"))))
  return ["/bin/bash", "/bin/zsh", "/bin/sh"]
}

function select(file: string | undefined, options?: Options, opts?: { compatible?: boolean }, bin?: string) {
  if (file && (!opts?.compatible || compatible(file))) {
    const shell = executable(file, options, bin)
    if (shell) return shell
  }
  if (process.platform === "win32") return win(options, bin)[0]
  return fallback(bin)
}

export function gitbash(options?: Options, bin?: string) {
  if (process.platform !== "win32") return
  if (options?.gitbash) return options.gitbash
  const git = findExecutable("git", bin)
  if (!git) return
  return gitBashCandidates(git).find((file) => stat(file)?.size)
}

function fallback(bin?: string) {
  if (process.platform === "darwin") return "/bin/zsh"
  const bash = findExecutable("bash", bin)
  if (bash) return bash
  return "/bin/sh"
}

/** The configured shell, when it is not on this machine and another one is used instead. */
export function missing(configShell: string, options?: Options, bin?: string) {
  return executable(configShell, options, bin) ? undefined : configShell
}

export function name(file: string) {
  // A Windows machine names its shell the Windows way (`C:\…\pwsh.exe`) whatever this server runs on.
  if (process.platform === "win32" || /^[A-Za-z]:[\\/]|\\|\.exe$/i.test(file))
    return path.win32.parse(FSUtil.windowsPath(file)).name.toLowerCase()
  return path.basename(file).toLowerCase()
}

export function login(file: string) {
  return meta(file)?.login === true
}

export function ps(file: string) {
  return meta(file)?.ps === true
}

function info(file: string, options?: Options, bin?: string): Item {
  const item = full(file, options, bin)
  const n = name(item)
  return {
    path: item,
    name: executable(n, options, bin) ? n : item,
    acceptable: compatible(item),
  }
}

export function args(file: string, command: string) {
  const n = name(file)
  if (n === "cmd") return ["/c", command]
  if (ps(file)) return ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", command]
  // zsh aborts the whole line on an unmatched glob; pass it through literally as bash does.
  if (n === "zsh") return ["+o", "nomatch", "-c", command]
  return ["-c", command]
}

// Resolve afresh so removing a shell does not leave terminals using a stale cached path.
export function environment(bin?: string, filter?: { compatible?: boolean }) {
  return select(process.env.SHELL, undefined, filter, bin)
}

let defaultConfigured: { bin?: string; value: string } | undefined
let defaultCompatible: { bin?: string; value: string } | undefined

export function resolve(input: ResolveInput, configShell?: string, options?: Options, bin?: string) {
  const filter = input.priority === "compat" ? { compatible: true } : undefined
  if (configShell) return select(configShell, options, filter, bin)
  if (options?.gitbash) return select(process.env.SHELL, options, filter, bin)
  const cached = input.priority === "compat" ? defaultCompatible : defaultConfigured
  if (cached && cached.bin === bin) return cached.value
  const value = environment(bin, filter)
  if (input.priority === "compat") defaultCompatible = { bin, value }
  if (input.priority === "config") defaultConfigured = { bin, value }
  return value
}
resolve.reset = () => {
  defaultConfigured = undefined
  defaultCompatible = undefined
}

export async function list(options?: Options, bin?: string): Promise<Item[]> {
  const shells = process.platform === "win32" ? win(options, bin) : await unix()
  return shells.filter((shell) => executable(shell, options, bin)).map((shell) => info(shell, options, bin))
}

const layer = (options?: Options) =>
  Layer.effect(
    Service,
    Effect.gen(function* () {
      const global = yield* Global.Service
      const bus = yield* Bus.Service
      const warned = new Set<string>()
      const state = State.create<Data, Editor>({
        name: "shell-select",
        initial: () => ({}),
        notify: State.changes(
          (data) => data.shell ?? null,
          () => bus.publish(Event.Updated, {}).pipe(Effect.asVoid),
        ),
        editor: (editor) => ({
          configure: (shell) => {
            editor.shell = shell
          },
        }),
      })
      return Service.of({
        transform: state.transform,
        reload: state.reload,
        resolve: (input) =>
          Effect.suspend(() => {
            const configured = state.get().shell
            const used = resolve(input, configured, options, global.bin)
            const absent = configured ? missing(configured, options, global.bin) : undefined
            if (!absent || warned.has(absent)) return Effect.succeed(used)
            warned.add(absent)
            return Effect.logWarning(`The configured shell "${absent}" was not found; commands run with ${used}`).pipe(
              Effect.as(used),
            )
          }),
        list: () => Effect.promise(() => list(options, global.bin)),
      })
    }),
  )

export function configured(options?: Options) {
  return makeLocationNode({ service: Service, layer: layer(options), deps: [Global.node, Bus.node] })
}

export const node = configured()
