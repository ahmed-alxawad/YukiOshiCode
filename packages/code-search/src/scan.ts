import { readFileSync, realpathSync } from "node:fs"
import { lstat, readFile, readdir } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import ignore, { type Ignore } from "ignore"
import { readGitExcludes, type GitExcludes } from "./git-excludes"

export const MAX_FILE_BYTES = 1024 * 1024
export const MAX_LISTED_FILES = 50_000

/** Ignore files are read from every folder on the way to a path, and deeper rules override shallower ones. */
export const IGNORE_FILE_NAMES = [".gitignore", ".opencodeignore", ".yukioshiignore", ".kilocodeignore"] as const

/** Always skipped, whatever the ignore files say. */
const ALWAYS_SKIPPED_SEGMENTS = new Set([".git", "node_modules"])

export const DEFAULT_EXTENSIONS: readonly string[] = [
  ".c", ".cc", ".cpp", ".cs", ".dart", ".ex", ".exs", ".go", ".h", ".hpp", ".hs",
  ".java", ".js", ".jsx", ".kt", ".lua", ".md", ".mjs", ".cjs", ".php", ".py", ".rb",
  ".rs", ".scala", ".sh", ".swift", ".ts", ".tsx",
]

/** Told about each file or folder that is left out because this user may not read it. */
export type SkipListener = (relPath: string) => void

export interface FileFilter {
  allowsDirectory(relPath: string): boolean
  allowsFile(relPath: string): boolean
}

/** Trims, lowercases, adds the leading dot, then sorts and removes duplicates. */
export function normalizeExtensions(list: readonly string[]): string[] {
  const normalized = list
    .map((ext) => ext.trim().toLowerCase())
    .map((ext) => (ext.startsWith(".") ? ext : `.${ext}`))
    .filter((ext) => ext !== ".")
  return [...new Set(normalized)].sort()
}

/**
 * Why this folder is never indexed, or undefined. A file system root, the home folder and the folders above it hold
 * far more than one project, private files included.
 */
export function refusedRoot(root: string, home: string = os.homedir()): string | undefined {
  const resolved = realPath(root)
  const below = path.relative(resolved, realPath(home))
  const holdsHome = below !== ".." && !below.startsWith(`..${path.sep}`) && !path.isAbsolute(below)
  if (!holdsHome && path.dirname(resolved) !== resolved) return undefined
  return `Code search does not index ${resolved}: it is the filesystem root, your home folder or a folder above it. Open a project folder to use code search.`
}

function realPath(folder: string): string {
  try {
    return realpathSync.native(folder)
  } catch (error) {
    if (isGone(error) || isUnreadable(error)) return path.resolve(folder)
    throw error
  }
}

/** Refuses the folders `refusedRoot` names. */
export async function createFileFilter(
  root: string,
  extensions?: readonly string[],
  onSkip: SkipListener = () => {},
): Promise<FileFilter> {
  assertProjectFolder(root)
  const allowed = new Set(normalizeExtensions(extensions ?? DEFAULT_EXTENSIONS))
  if (allowed.size === 0) throw new Error("File extension list must not be empty")
  const rules = new FolderRules(root, onSkip)
  return {
    allowsDirectory: (relPath) => !hasSkippedSegment(relPath) && !isExcluded(rules, relPath, true),
    allowsFile: (relPath) =>
      !hasSkippedSegment(relPath) &&
      allowed.has(path.posix.extname(relPath).toLowerCase()) &&
      !isExcluded(rules, relPath, false),
  }
}

/** Returns relative, forward-slash file paths. Symlinks are not followed. */
export async function listFiles(root: string, filter: FileFilter, onSkip: SkipListener = () => {}): Promise<string[]> {
  assertProjectFolder(root)
  const found: string[] = []
  await walk(root, "", filter, found, onSkip)
  return found.sort()
}

/**
 * Returns the file text, or undefined when the file is missing, unreadable, too large, binary or not a regular
 * file. Only an unreadable one is reported, as the person can do something about it.
 */
export async function readIndexable(
  root: string,
  relPath: string,
  onSkip: SkipListener = () => {},
): Promise<string | undefined> {
  const absPath = resolveInside(root, relPath)
  try {
    // A folder on the way may have become a link since it was listed, which would read from outside the project.
    if (await hasLinkedFolder(root, relPath)) return undefined
    const info = await lstat(absPath)
    if (!info.isFile() || info.size > MAX_FILE_BYTES) return undefined
    const bytes = await readFile(absPath)
    if (bytes.byteLength > MAX_FILE_BYTES || bytes.includes(0)) return undefined
    return bytes.toString("utf8")
  } catch (error) {
    if (isUnreadable(error)) onSkip(relPath)
    else if (!isGone(error)) throw error
    return undefined
  }
}

async function hasLinkedFolder(root: string, relPath: string): Promise<boolean> {
  const folders = relPath.split("/").slice(0, -1)
  for (let depth = 1; depth <= folders.length; depth++) {
    if ((await lstat(path.join(root, ...folders.slice(0, depth)))).isSymbolicLink()) return true
  }
  return false
}

async function walk(
  root: string,
  relDir: string,
  filter: FileFilter,
  found: string[],
  onSkip: SkipListener,
): Promise<void> {
  const entries = await readFolder(root, relDir, onSkip)
  for (const entry of entries) {
    if (found.length >= MAX_LISTED_FILES) return
    const relPath = relDir === "" ? entry.name : `${relDir}/${entry.name}`
    if (entry.isSymbolicLink()) continue
    if (entry.isDirectory()) {
      if (filter.allowsDirectory(relPath)) await walk(root, relPath, filter, found, onSkip)
    } else if (entry.isFile() && filter.allowsFile(relPath)) {
      found.push(relPath)
    }
  }
}

/** A folder below the root may be locked or deleted mid-scan; the root itself failing is a real error. */
async function readFolder(root: string, relDir: string, onSkip: SkipListener) {
  try {
    return await readdir(path.join(root, relDir), { withFileTypes: true })
  } catch (error) {
    if (relDir === "" || !(isUnreadable(error) || isGone(error))) throw error
    if (isUnreadable(error)) onSkip(relDir)
    return []
  }
}

/**
 * Ignore rules per folder, loaded on first use. Loading is synchronous because the watcher
 * asks the filter from its callbacks; a rule change triggers a rescan that builds a new filter.
 */
class FolderRules {
  private readonly cache = new Map<string, Ignore | undefined>()

  /** Git's rules from outside the tree; every folder's own rules override them. */
  readonly git: GitExcludes
  readonly excluded: Ignore

  constructor(
    private readonly root: string,
    private readonly onSkip: SkipListener,
  ) {
    this.git = readGitExcludes(root)
    this.excluded = ignore().add(this.git.patterns.join("\n"))
  }

  /** The rules of one folder (relative, "" for the root), or undefined when it has no ignore files. */
  forFolder(relFolder: string): Ignore | undefined {
    if (!this.cache.has(relFolder)) this.cache.set(relFolder, this.load(relFolder))
    return this.cache.get(relFolder)
  }

  private load(relFolder: string): Ignore | undefined {
    const ignorer = ignore()
    let found = false
    for (const name of IGNORE_FILE_NAMES) {
      let text: string | undefined
      try {
        text = readTextSyncIfPresent(path.join(this.root, relFolder, name))
      } catch (error) {
        if (relFolder === "" || !isUnreadable(error)) throw error
        // Unknown rules could name files that must never reach an embedder, so the whole folder is left out.
        this.onSkip(relFolder)
        return ignore().add("*")
      }
      if (text !== undefined) {
        ignorer.add(text)
        found = true
      }
    }
    return found ? ignorer : undefined
  }
}

/**
 * A folder's rules apply to everything below it. Shallower folders are checked first, so a
 * deeper rule (including a negation) overrides them. A directory excluded by any rule is
 * excluded for everything below it, so negations cannot bring back files inside it.
 */
function isExcluded(rules: FolderRules, relPath: string, isDir: boolean): boolean {
  const parts = relPath.split("/")
  for (let depth = 1; depth < parts.length; depth++) {
    if (decide(rules, parts.slice(0, depth), true)) return true
  }
  return decide(rules, parts, isDir)
}

function decide(rules: FolderRules, parts: string[], isDir: boolean): boolean {
  let ignored = rules.excluded.test(rules.git.prefix + parts.join("/") + (isDir ? "/" : "")).ignored
  for (let base = 0; base < parts.length; base++) {
    const folderRules = rules.forFolder(parts.slice(0, base).join("/"))
    if (folderRules === undefined) continue
    const rel = parts.slice(base).join("/") + (isDir ? "/" : "")
    const result = folderRules.test(rel)
    if (result.ignored) ignored = true
    else if (result.unignored) ignored = false
  }
  return ignored
}

function assertProjectFolder(root: string): void {
  const reason = refusedRoot(root)
  if (reason !== undefined) throw new Error(reason)
}

function hasSkippedSegment(relPath: string): boolean {
  return relPath.split("/").some((segment) => ALWAYS_SKIPPED_SEGMENTS.has(segment))
}

function resolveInside(root: string, relPath: string): string {
  const base = path.resolve(root)
  const absPath = path.resolve(base, relPath)
  const relative = path.relative(base, absPath)
  if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) {
    throw new Error(`Path escapes the workspace root: ${relPath}`)
  }
  return absPath
}

/** A missing ignore file is normal; any other read failure is raised, not treated as "no rules". */
function readTextSyncIfPresent(absPath: string): string | undefined {
  try {
    return readFileSync(absPath, "utf8")
  } catch (error) {
    if (isGone(error)) return undefined
    throw error
  }
}

/** Missing now, although it was listed a moment ago. */
function isGone(error: unknown): boolean {
  return ["ENOENT", "ENOTDIR", "EISDIR", "ELOOP"].includes(errorCode(error))
}

function isUnreadable(error: unknown): boolean {
  return ["EACCES", "EPERM"].includes(errorCode(error))
}

function errorCode(error: unknown): string {
  return error instanceof Error && "code" in error ? String(error.code) : ""
}
