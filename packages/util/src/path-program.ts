// Finds programs that PATH names. On Windows, CreateProcess, libuv and the `which` package 2.x and 6.x all search the
// current folder before PATH unless NoDefaultCurrentDirectoryInExePath is set, and that variable is not honoured by
// every layer (cross-spawn's `which` 2.x ignores it). So a bare program name is resolved here to an absolute path
// from PATH, and the current folder is never searched. Relative and empty PATH entries are skipped.
import fs from "node:fs"
import path from "node:path"
import { windowsDirectory } from "./windows-system-program.js"

export type ProgramOptions = {
  platform?: NodeJS.Platform
  env?: NodeJS.ProcessEnv
  /** Tests inject the file check; the default stats the file and accepts Store app execution aliases. */
  isFile?: (file: string) => boolean
  /** The Windows folder, read only when a name is missing; tests inject it. */
  directory?: string
}

// What cmd.exe uses when PATHEXT is not set.
export const DEFAULT_PATHEXT = ".COM;.EXE;.BAT;.CMD"

const variable = (env: NodeJS.ProcessEnv, name: string) => {
  const key = Object.keys(env).find((item) => item.toUpperCase() === name)
  return key === undefined ? undefined : env[key]
}

// A drive-relative entry such as `C:tools` or a rooted `\tools` depends on the current folder, so it is not absolute.
const isAbsoluteEntry = (platform: NodeJS.Platform, entry: string) =>
  platform === "win32" ? /^(?:[A-Za-z]:[\\/]|\\\\)/.test(entry) : entry.startsWith("/")

/** A name with a folder part is a path, not a PATH lookup. */
export const hasFolder = (name: string) => /[\\/]/.test(name)

/** The PATH folders that may be searched, in order: absolute ones only. */
export function pathFolders(options: ProgramOptions = {}): string[] {
  const platform = options.platform ?? process.platform
  // An environment without PATH falls back to this process's, as cross-spawn and libuv do.
  const value = variable(options.env ?? process.env, "PATH") ?? variable(process.env, "PATH")
  if (!value) return []
  const delimiter = platform === "win32" ? ";" : ":"
  return value
    .split(delimiter)
    .map((entry) => entry.trim().replace(/^"(.*)"$/, "$1"))
    .filter((entry) => isAbsoluteEntry(platform, entry))
}

// A name that already ends in a PATHEXT extension is tried as it is, as cmd.exe does.
function candidates(name: string, platform: NodeJS.Platform, env: NodeJS.ProcessEnv): string[] {
  if (platform !== "win32") return [name]
  const extensions = (variable(env, "PATHEXT") || DEFAULT_PATHEXT)
    .split(";")
    .map((item) => item.trim())
    .filter(Boolean)
  const ext = path.win32.extname(name).toLowerCase()
  if (ext && extensions.some((item) => item.toLowerCase() === ext)) return [name]
  return extensions.map((item) => name + item)
}

function isProgram(file: string, platform: NodeJS.Platform): boolean {
  let stat: fs.Stats
  try {
    stat = fs.statSync(file)
  } catch {
    // Store app execution aliases are reparse points that stat refuses; they still launch. Elsewhere this is a broken link.
    if (platform !== "win32") return false
    try {
      return fs.lstatSync(file).isSymbolicLink()
    } catch {
      return false
    }
  }
  if (!stat.isFile()) return false
  // Windows has no execute bit: the extension is the test.
  if (platform === "win32") return true
  try {
    fs.accessSync(file, fs.constants.X_OK)
    return true
  } catch {
    return false
  }
}

/**
 * The absolute path of the program that PATH names first, or null. Returns null for a name with a folder part: those
 * are paths and are not looked up.
 */
export function findProgram(name: string, options: ProgramOptions = {}): string | null {
  if (name === "" || hasFolder(name)) return null
  const platform = options.platform ?? process.platform
  const env = options.env ?? process.env
  const isFile = options.isFile ?? ((file: string) => isProgram(file, platform))
  const join = platform === "win32" ? path.win32.join : path.posix.join
  const files = candidates(name, platform, env)
  for (const folder of pathFolders({ platform, env })) {
    for (const file of files) {
      const full = join(folder, file)
      if (isFile(full)) return full
    }
  }
  return null
}

/**
 * The file to pass to a spawn for `name`. Off Windows, and for a shell command, the name is unchanged. On Windows a
 * name PATH does not hold becomes an absolute path under the Windows folder, which fails with ENOENT, so the current
 * folder is still not searched.
 */
export function programFile(name: string, options: ProgramOptions = {}): string {
  const platform = options.platform ?? process.platform
  if (platform !== "win32" || hasFolder(name)) return name
  return findProgram(name, { ...options, platform }) ?? path.win32.join(options.directory ?? windowsDirectory(), name)
}
