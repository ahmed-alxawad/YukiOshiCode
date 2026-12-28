import fs from "node:fs"
import path from "node:path"

// Chromium-family browsers the browser MCP server can drive. Nothing is downloaded: when none is
// installed the caller tells the user which one to install.
export const ENGINES = ["brave", "chrome", "chromium", "msedge"] as const
export type Engine = (typeof ENGINES)[number]

export interface Found {
  readonly engine: Engine
  readonly path: string
}

/** The machine the search runs on. Injected so that tests can describe any machine. */
export interface Deps {
  readonly platform: NodeJS.Platform
  readonly env: Record<string, string | undefined>
  readonly exists: (file: string) => boolean
  readonly which: (command: string) => string | undefined
}

const isFile = (file: string) => fs.statSync(file, { throwIfNoEntry: false })?.isFile() ?? false

// The first file named `command` in the folders of PATH. Windows programs carry an extension, so they are found by name too.
function which(command: string, env: Record<string, string | undefined>, platform: NodeJS.Platform) {
  const folders = (env.PATH ?? env.Path ?? "").split(platform === "win32" ? path.win32.delimiter : path.delimiter)
  const exts = platform === "win32" ? (env.PATHEXT ?? ".EXE;.CMD;.BAT").split(";") : [""]
  for (const folder of folders) {
    if (!folder) continue
    for (const ext of exts) {
      const candidate = path.join(folder, command + ext)
      if (isFile(candidate)) return candidate
    }
  }
  return undefined
}

export const defaultDeps: Deps = {
  platform: process.platform,
  env: process.env,
  exists: isFile,
  which: (command) => which(command, process.env, process.platform),
}

interface Places {
  readonly commands: readonly string[]
  readonly files: readonly string[]
}

const LINUX: Record<Engine, Places> = {
  brave: {
    commands: ["brave-browser", "brave-browser-stable", "brave"],
    files: [
      "/usr/bin/brave-browser",
      "/usr/sbin/brave-browser",
      "/opt/brave.com/brave/brave-browser",
      "/snap/bin/brave",
    ],
  },
  chrome: {
    commands: ["google-chrome", "google-chrome-stable"],
    files: ["/usr/bin/google-chrome", "/opt/google/chrome/chrome"],
  },
  chromium: {
    commands: ["chromium", "chromium-browser"],
    files: ["/usr/bin/chromium", "/usr/lib/chromium/chromium", "/snap/bin/chromium"],
  },
  msedge: {
    commands: ["microsoft-edge", "microsoft-edge-stable"],
    files: ["/usr/bin/microsoft-edge", "/opt/microsoft/msedge/msedge"],
  },
}

const MACOS_PROGRAMS: Record<Engine, string> = {
  brave: "Brave Browser.app/Contents/MacOS/Brave Browser",
  chrome: "Google Chrome.app/Contents/MacOS/Google Chrome",
  chromium: "Chromium.app/Contents/MacOS/Chromium",
  msedge: "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
}

// Relative to each of the Windows install folders below (per machine and per user).
const WINDOWS_PROGRAMS: Record<Engine, string> = {
  brave: "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
  chrome: "Google\\Chrome\\Application\\chrome.exe",
  chromium: "Chromium\\Application\\chrome.exe",
  msedge: "Microsoft\\Edge\\Application\\msedge.exe",
}
const WINDOWS_FOLDERS = ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]

function placesFor(engine: Engine, deps: Deps): Places {
  if (deps.platform === "darwin") {
    const folders = ["/Applications", deps.env.HOME && path.posix.join(deps.env.HOME, "Applications")]
    return {
      commands: [],
      files: folders.flatMap((folder) => (folder ? [path.posix.join(folder, MACOS_PROGRAMS[engine])] : [])),
    }
  }
  if (deps.platform === "win32") {
    const files = WINDOWS_FOLDERS.flatMap((name) => {
      const folder = deps.env[name]
      return folder ? [path.win32.join(folder, WINDOWS_PROGRAMS[engine])] : []
    })
    return { commands: [], files }
  }
  return LINUX[engine]
}

function findEngine(engine: Engine, deps: Deps): Found | undefined {
  const places = placesFor(engine, deps)
  for (const command of places.commands) {
    const found = deps.which(command)
    if (found) return { engine, path: found }
  }
  const file = places.files.find((candidate) => deps.exists(candidate))
  return file ? { engine, path: file } : undefined
}

/** The first installed browser in the order of ENGINES, or only the one named by `engine`. */
export function findBrowser(engine: Engine | undefined, deps: Deps = defaultDeps): Found | undefined {
  for (const candidate of engine ? [engine] : ENGINES) {
    const found = findEngine(candidate, deps)
    if (found) return found
  }
  return undefined
}

export function hasNpx(deps: Deps = defaultDeps): boolean {
  return deps.which("npx") !== undefined
}
