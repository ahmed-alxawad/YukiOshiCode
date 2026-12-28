/**
 * The ignore rules git keeps outside the tree: the repository's `info/exclude` and the user's global excludes file.
 * The files are read here and git is never started, so nothing in the project can make this run a program. The
 * repository's own git config is not read.
 */
import { readFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"

export interface GitExcludes {
  /** The patterns, the global ones first so that the repository's override them. */
  patterns: string[]
  /** The workspace relative to the top of its repository, "" or ending in "/". */
  prefix: string
}

/** A chain of includes longer than this is a loop. */
const MAX_INCLUDE_DEPTH = 10

export function readGitExcludes(root: string, env: NodeJS.ProcessEnv = process.env): GitExcludes {
  const home = env.HOME || os.homedir()
  const repository = findRepository(path.resolve(root), home)
  const top = repository?.top ?? path.resolve(root)
  const xdg = env.XDG_CONFIG_HOME || path.join(home, ".config")
  const configs = env.GIT_CONFIG_GLOBAL
    ? [env.GIT_CONFIG_GLOBAL]
    : [path.join(xdg, "git", "config"), path.join(home, ".gitconfig")]
  const chosen = configs.reduce<string | undefined>((found, file) => excludesFileIn(file, home, 0) ?? found, undefined)
  const files = [chosen === undefined ? path.join(xdg, "git", "ignore") : path.resolve(top, chosen)]
  if (repository) files.push(path.join(repository.commonDir, "info", "exclude"))
  const prefix = path.relative(top, path.resolve(root)).split(path.sep).join("/")
  return {
    patterns: files.map(readIfPresent).filter((text) => text !== undefined),
    prefix: prefix === "" ? "" : `${prefix}/`,
  }
}

/** Walks up from the workspace; a repository of the home folder itself does not count for the projects in it. */
function findRepository(root: string, home: string): { top: string; commonDir: string } | undefined {
  for (let folder = root; folder !== path.resolve(home); folder = path.dirname(folder)) {
    const commonDir = commonDirOf(path.join(folder, ".git"))
    if (commonDir !== undefined) return { top: folder, commonDir }
    if (path.dirname(folder) === folder) break
  }
  return undefined
}

/** In a worktree `.git` is a file naming its git folder, which names the folder shared with the main checkout. */
function commonDirOf(dotGit: string): string | undefined {
  let text: string | undefined
  try {
    text = readFileSync(dotGit, "utf8")
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EISDIR") return dotGit
    if (isMissing(error)) return undefined
    throw error
  }
  const named = /^gitdir:\s*(.+?)\s*$/m.exec(text)?.[1]
  if (named === undefined) return undefined
  const gitDir = path.resolve(path.dirname(dotGit), named)
  const common = readIfPresent(path.join(gitDir, "commondir"))?.trim()
  return common ? path.resolve(gitDir, common) : gitDir
}

/** The last `core.excludesFile` of a config file of the user, following its unconditional includes. */
function excludesFileIn(file: string, home: string, depth: number): string | undefined {
  if (depth > MAX_INCLUDE_DEPTH) return undefined
  const text = readIfPresent(file)
  if (text === undefined) return undefined
  let section = ""
  let found: string | undefined
  for (const raw of text.split(/\r?\n/)) {
    let line = raw.trim()
    const header = /^\[([^\]]*)\]/.exec(line)
    if (header) {
      section = header[1]!.trim().toLowerCase()
      line = line.slice(header[0].length).trim()
    }
    const entry = /^([A-Za-z][A-Za-z0-9-]*)\s*=\s*(.*)$/.exec(line)
    if (!entry) continue
    const key = `${section}.${entry[1]!.toLowerCase()}`
    if (key !== "core.excludesfile" && key !== "include.path") continue
    const value = expandHome(configValue(entry[2]!), home)
    if (key === "core.excludesfile") found = value
    else found = excludesFileIn(path.resolve(path.dirname(file), value), home, depth + 1) ?? found
  }
  return found
}

/** Removes quotes, escapes and a trailing comment, as git reads a value. */
function configValue(raw: string): string {
  let value = ""
  let quoted = false
  for (let index = 0; index < raw.length; index++) {
    const char = raw[index]!
    if (char === "\\") value += raw[++index] ?? ""
    else if (char === '"') quoted = !quoted
    else if (!quoted && (char === "#" || char === ";")) break
    else value += char
  }
  return value.trim()
}

function expandHome(value: string, home: string): string {
  return value === "~" || value.startsWith("~/") ? path.join(home, value.slice(2)) : value
}

/** A missing file has no rules; one that cannot be read is an error, since it may name private files. */
function readIfPresent(file: string): string | undefined {
  try {
    return readFileSync(file, "utf8")
  } catch (error) {
    if (isMissing(error)) return undefined
    throw error
  }
}

function isMissing(error: unknown): boolean {
  return ["ENOENT", "ENOTDIR", "EISDIR"].includes((error as NodeJS.ErrnoException).code ?? "")
}
