export * as ProjectTrust from "./trust.js"

import { createHash, randomUUID } from "node:crypto"
import { execFile } from "node:child_process"
import { mkdir, readdir, readFile, rm, realpath, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { isDeepStrictEqual, promisify } from "node:util"
import { type ParseError, parse as parseJsonc } from "jsonc-parser"
import { isRecord } from "@yukioshi/util/record"
import { ConfigAgentDefinition } from "../config/agent-definition.js"
import { ConfigMarkdown } from "../config/markdown.js"
import { ConfigNormalize } from "../config/normalize.js"
import { ConfigUntrusted } from "../config/untrusted.js"
import { renameWithRetry } from "../schedule/store.js"
import { internalGitArgs, internalGitEnvironment, internalGitTimeout } from "../git-internal.js"
import { mayRun } from "./program.js"

export { renameWithRetry }

const VERSION = 1
const STORE_FILE = "project-trust.json"
const CONFIG_NAMES = new Set(["yukioshi.json", "yukioshi.jsonc", "opencode.json", "opencode.jsonc", "tui.json", "tui.jsonc"])
const CONFIG_DIR = /(^|\/)\.(yukioshi|opencode)\//
const AGENT_FILE = /(^|\/)\.(yukioshi|opencode)\/(agent|agents|mode|modes)\//
const COMMAND_FILE = /(^|\/)\.(yukioshi|opencode)\/(command|commands)\//
const AGENT_KEYS = ["permissions", "permission", "request", "tools", "hooks", "mcpServers", "memory"]
// YukiOshi writes these itself when it opens a trusted project; package.json stays covered.
const GENERATED = new Set([".gitignore", "package-lock.json", "bun.lock", "bun.lockb"])

export type Status = "trusted" | "changed" | "untrusted"

interface Entry {
  readonly path: string
  readonly trustedAt: string
  readonly fingerprint: string
}

interface Store {
  readonly version: typeof VERSION
  readonly projects: readonly Entry[]
}

/** Resolves the folder to its real path, so a symlink and its target share one trust decision. */
export async function canonical(directory: string) {
  return realpath(path.resolve(directory))
}

/**
 * The folder that trust decides for a project: its git repository root, or the folder itself outside a repository.
 * Same rule as the config loader's trust root, so the CLI grants trust to the folder the loader checks.
 */
export async function resolveRoot(directory: string): Promise<string> {
  const folder = await canonical(directory)
  const repository = await promisify(execFile)("git", internalGitArgs(["-C", folder, "rev-parse", "--show-toplevel"]), {
    env: internalGitEnvironment(),
    timeout: internalGitTimeout(),
    windowsHide: true,
  }).then(
    (result) => result.stdout.trim(),
    () => "",
  )
  return repository ? canonical(repository) : folder
}

/**
 * Hashes everything in the project that an untrusted project may not use: the settings `ConfigUntrusted` drops, the
 * files of the config folders that run or authorize something, and the project files those settings name. Other
 * settings and prompt text may change freely.
 */
export async function fingerprint(root: string): Promise<string> {
  const hash = createHash("sha256")
  const add = (name: string, content: string) => hash.update(`${name}\0${content}\0`)
  for (const file of await projectFiles(root)) {
    const absolute = path.join(root, file)
    const base = path.posix.basename(file)
    const config = CONFIG_NAMES.has(base)
    if (!config && (!CONFIG_DIR.test(file) || GENERATED.has(base))) continue
    const text = await readOptional(absolute)
    if (text === undefined) continue
    if (config) {
      const removed = removedSettings(text)
      if (removed === undefined) {
        add(file, text)
        continue
      }
      if (Object.keys(removed).length === 0) continue
      add(file, JSON.stringify(removed))
      for (const referenced of await referencedFiles(root, path.dirname(absolute), removed)) {
        add(`${file} -> ${path.relative(root, referenced)}`, (await readOptional(referenced)) ?? "")
      }
      continue
    }
    if (!file.endsWith(".md")) {
      add(file, text)
      continue
    }
    // Markdown is prompt text, except for the parts of agents and commands that authorize or run something.
    const markdown = ConfigMarkdown.parseOption(text)
    if (!markdown) continue
    if (AGENT_FILE.test(file)) {
      const selected = AGENT_KEYS.flatMap((key) => (markdown.data[key] === undefined ? [] : [[key, markdown.data[key]]]))
      const withheld = withheldAgentFields(markdown.data)
      if (selected.length || withheld.length) add(file, JSON.stringify([selected, withheld]))
    }
    if (COMMAND_FILE.test(file) && ConfigUntrusted.runsShell(markdown.content)) add(file, markdown.content)
  }
  return hash.digest("hex")
}

/**
 * What the loader takes out of an untrusted project's agent file, after reading it: legacy fields such as temperature,
 * or unknown ones, end up in the model request.
 */
function withheldAgentFields(data: Record<string, unknown>) {
  const outcome = ConfigAgentDefinition.fromFields({ name: "agent", data, body: "" })
  if (outcome._tag !== "Agent") return []
  const agent: Record<string, unknown> = { ...outcome.agent }
  const kept = (ConfigUntrusted.agent(agent) ?? {}) as Record<string, unknown>
  return Object.entries(agent).filter(([key, value]) => value !== undefined && !isDeepStrictEqual(kept[key], value))
}

/** The settings of a config file that need trust, or undefined when the file cannot be read as config. */
function removedSettings(text: string) {
  const errors: ParseError[] = []
  const input: unknown = parseJsonc(text, errors, { allowTrailingComma: true })
  if (errors.length) return undefined
  const normalized = ConfigNormalize.normalize(input)
  if (normalized.type === "rejected") return undefined
  return ConfigUntrusted.restrict(normalized.encoded).removed
}

/**
 * The project's files could not be listed in time. Trust is then neither granted nor revoked: the stored decision stays,
 * and callers report that the check must be run again rather than treating the project as changed or untrusted.
 */
export class ProjectFilesUnchecked extends Error {
  constructor() {
    super(
      "The project's files could not be checked in time, so its trust could not be decided. Run the command again, or raise YUKIOSHI_GIT_TIMEOUT_MS for a very large repository.",
    )
    this.name = "ProjectFilesUnchecked"
  }
}

/** Project files relative to the root, sorted. Git lists them when it can; the root's config folders always count. */
async function projectFiles(root: string) {
  const listed = await promisify(execFile)("git", internalGitArgs(["ls-files", "-co", "--exclude-standard", "-z"]), {
    cwd: root,
    env: internalGitEnvironment(),
    timeout: internalGitTimeout(),
    windowsHide: true,
    maxBuffer: 64 * 1024 * 1024,
  }).then(
    (result) => result.stdout.split("\0").filter(Boolean),
    // Only a time limit is an error: a folder that is no repository lists its config folders, as before.
    (error: { killed?: boolean }) => {
      if (error?.killed) throw new ProjectFilesUnchecked()
      return [...CONFIG_NAMES]
    },
  )
  const folders = await Promise.all([".opencode", ".yukioshi"].map((folder) => walk(root, folder)))
  return [...new Set([...listed, ...folders.flat()])].filter((file) => !file.includes("node_modules/")).sort()
}

async function walk(root: string, folder: string): Promise<string[]> {
  const entries = await readdir(path.join(root, folder), { withFileTypes: true }).catch(
    (error: NodeJS.ErrnoException) => {
      // A folder that cannot be listed cannot be loaded either.
      if (["ENOENT", "ENOTDIR", "EACCES", "EPERM"].includes(error.code ?? "")) return []
      throw error
    },
  )
  const found = await Promise.all(
    entries.map((entry) => {
      const child = `${folder}/${entry.name}`
      if (entry.name === "node_modules") return []
      return entry.isDirectory() ? walk(root, child) : [child]
    }),
  )
  return found.flat()
}

function strings(value: unknown): string[] {
  if (typeof value === "string") return [value]
  if (Array.isArray(value)) return value.flatMap(strings)
  return isRecord(value) ? Object.values(value).flatMap(strings) : []
}

/**
 * Files inside the project that the settings name directly, such as a local plugin or an MCP server script. A named
 * folder counts with all its files. What those files import in turn is not followed.
 */
async function referencedFiles(root: string, configDirectory: string, settings: unknown) {
  const found = new Set<string>()
  for (const token of strings(settings).flatMap((text) => text.split(/\s+/))) {
    const value = token.replace(/^["']+|["']+$/g, "")
    if (!value || value.startsWith("-")) continue
    if (value.startsWith("file://") && !URL.canParse(value)) continue
    const candidate = value.startsWith("file://") ? fileURLToPath(value) : path.resolve(configDirectory, value)
    const relative = path.relative(root, candidate)
    if (!relative || relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) continue
    const info = await stat(candidate).catch(() => undefined)
    if (info?.isFile()) found.add(candidate)
    if (info?.isDirectory()) {
      for (const file of await walk(root, relative.split(path.sep).join("/"))) found.add(path.join(root, file))
    }
  }
  return [...found].sort()
}

export async function status(root: string, stateDir: string): Promise<Status> {
  const entry = (await readStore(stateDir)).projects.find((item) => item.path === root)
  if (!entry) return "untrusted"
  return entry.fingerprint === (await fingerprint(root)) ? "trusted" : "changed"
}

/**
 * Whether a program may start for this project. A program inside an untrusted project is that project's own code, so
 * it waits until the user trusts the project (`yukioshi trust`). A bare name is searched on PATH, not in the project.
 */
export async function mayStartProgram(program: string, project: string, stateDir: string): Promise<boolean> {
  if (path.basename(program) === program) return true
  // A relative path such as ./tools/fmt is started from the project's folder.
  return mayRun(path.resolve(project, program), project, await trustedProject(project, stateDir))
}

/** Whether the user trusted this project as it is now. Anything unreadable counts as not trusted. */
export async function trustedProject(project: string, stateDir: string): Promise<boolean> {
  // A session in a subfolder of a repository is trusted like its root.
  const root = await resolveRoot(project).catch(() => undefined)
  if (root === undefined) return false
  const current = await status(root, stateDir).catch((error: unknown) => {
    if (error instanceof ProjectFilesUnchecked) throw error
    return "untrusted" as const
  })
  return current === "trusted"
}

// Grants and revocations of one store run one after another: each reads the whole file and writes it back, so two
// at once in one process would drop one of the entries.
const storeWrites = new Map<string, Promise<unknown>>()

function inStoreOrder<A>(stateDir: string, body: () => Promise<A>): Promise<A> {
  const run = (storeWrites.get(stateDir) ?? Promise.resolve()).then(body, body)
  storeWrites.set(stateDir, run.catch(() => undefined))
  return run
}

export function grant(root: string, stateDir: string): Promise<void> {
  return inStoreOrder(stateDir, async () => {
    const store = await readStore(stateDir)
    const entry: Entry = { path: root, trustedAt: new Date().toISOString(), fingerprint: await fingerprint(root) }
    await writeStore(stateDir, {
      version: VERSION,
      projects: [...store.projects.filter((item) => item.path !== root), entry],
    })
  })
}

export function revoke(root: string, stateDir: string): Promise<void> {
  return inStoreOrder(stateDir, async () => {
    const store = await readStore(stateDir)
    await writeStore(stateDir, { version: VERSION, projects: store.projects.filter((item) => item.path !== root) })
  })
}

/** Reads a file that may be absent; any other read error is reported, never treated as "no file". */
async function readOptional(file: string): Promise<string | undefined> {
  return readFile(file, "utf8").catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return undefined
    throw error
  })
}

/** A missing or damaged store means no project is trusted, which is the safe default. */
async function readStore(stateDir: string): Promise<Store> {
  const text = await readOptional(path.join(stateDir, STORE_FILE))
  if (text === undefined) return { version: VERSION, projects: [] }
  const data = parseStore(text)
  return data ?? { version: VERSION, projects: [] }
}

function parseStore(text: string): Store | undefined {
  let data: unknown
  try {
    data = JSON.parse(text)
  } catch {
    return undefined
  }
  if (typeof data !== "object" || data === null) return undefined
  const { version, projects } = data as { version?: unknown; projects?: unknown }
  if (version !== VERSION || !Array.isArray(projects)) return undefined
  const entries = projects.filter(
    (item): item is Entry =>
      typeof item === "object" &&
      item !== null &&
      typeof (item as Entry).path === "string" &&
      typeof (item as Entry).trustedAt === "string" &&
      typeof (item as Entry).fingerprint === "string",
  )
  return { version: VERSION, projects: entries }
}

/** Writes through a temporary file, so a crash cannot leave a half-written store behind. Only the user may read it. */
async function writeStore(stateDir: string, store: Store): Promise<void> {
  await mkdir(stateDir, { recursive: true, mode: 0o700 })
  const target = path.join(stateDir, STORE_FILE)
  // A fresh name each time: a leftover file would keep its old mode, and two writes must not share one.
  const temporary = `${target}.${process.pid}.${randomUUID()}.tmp`
  try {
    await writeFile(temporary, JSON.stringify(store, null, 2), { mode: 0o600 })
    await renameWithRetry(temporary, target)
  } catch (error) {
    await rm(temporary, { force: true })
    throw error
  }
}
