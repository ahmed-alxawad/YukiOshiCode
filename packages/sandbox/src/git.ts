import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs"
import path from "node:path"

/**
 * A sandboxed command may write inside `.git`, so that committing, stashing and branching work. What
 * must stay out of its reach are the places that make a later git run, outside the sandbox, start a
 * program: config files, hooks and the pointer files that lead git to another config or hooks folder.
 */
export interface GitProtection {
  /** Git folders outside the project that commits need: the shared folder of a linked worktree. */
  readonly writable: ReadonlyArray<string>
  /** Folders that must not be renamed or removed, or a new one could be put in their place. */
  readonly pinned: ReadonlyArray<string>
  /** Existing files and folders that stay read-only. */
  readonly readonly: ReadonlyArray<string>
  /** Files that do not exist and must not come to exist. */
  readonly absent: ReadonlyArray<string>
}

const NONE: GitProtection = { writable: [], pinned: [], readonly: [], absent: [] }

function beneath(root: string, target: string) {
  const relative = path.relative(root, target)
  return relative === "" || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative))
}

function read(file: string) {
  try {
    return readFileSync(file, "utf8")
  } catch {
    return undefined
  }
}

function real(target: string) {
  try {
    return realpathSync.native(target)
  } catch {
    return undefined
  }
}

function entries(dir: string) {
  try {
    return readdirSync(dir, { withFileTypes: true })
  } catch {
    return []
  }
}

function kind(target: string) {
  try {
    const stat = statSync(target)
    return stat.isDirectory() ? "directory" : "file"
  } catch {
    return undefined
  }
}

/** Every entry called `.git` under a root. The search does not go into them. */
function find(root: string) {
  const found: Array<string> = []
  const pending = [root]
  while (pending.length > 0) {
    const dir = pending.pop()!
    for (const entry of entries(dir)) {
      const target = path.join(dir, entry.name)
      if (entry.name.toLowerCase() === ".git") found.push(target)
      // Installed dependencies are not searched: they are large, and this runs before every command.
      else if (entry.isDirectory() && entry.name !== "node_modules") pending.push(target)
    }
  }
  return found
}

function values(config: string, key: string) {
  return [...config.matchAll(new RegExp(`^\\s*${key}\\s*=\\s*"?(.*?)"?\\s*$`, "gim"))].map((match) => match[1]!)
}

function expand(value: string, base: string, home: string) {
  return value.startsWith("~/") ? path.join(home, value.slice(2)) : path.resolve(base, value)
}

/**
 * A `.git` file names the real git folder. A project could name any folder there to have it made
 * writable, so a folder outside the project counts only if it points back at this checkout.
 */
function external(entry: string) {
  const target = read(entry)?.match(/^gitdir:\s*(.+?)\s*$/m)?.[1]
  const dir = target ? real(path.resolve(path.dirname(entry), target)) : undefined
  if (!dir) return undefined
  const back = read(path.join(dir, "gitdir"))?.trim()
  const common = read(path.join(dir, "commondir"))?.trim()
  if (back && common && real(path.resolve(dir, back)) === real(entry)) {
    const shared = real(path.resolve(dir, common))
    if (shared && beneath(path.join(shared, "worktrees"), dir)) return shared
    return undefined
  }
  const config = read(path.join(dir, "config"))
  const owns = config && values(config, "worktree").some((value) => real(path.resolve(dir, value)) === real(path.dirname(entry)))
  return owns ? dir : undefined
}

export function gitProtection(roots: ReadonlyArray<string>, home: string): GitProtection {
  if (roots.length === 0) return NONE
  const writable = new Set<string>()
  const pinned = new Set<string>()
  const locked = new Set<string>()
  const absent = new Set<string>()
  const globalHooks = values(read(path.join(home, ".gitconfig")) ?? "", "hooksPath")

  const lock = (target: string) => {
    const resolved = real(target)
    if (resolved) locked.add(resolved)
  }

  const visit = (dir: string, checkout: string) => {
    if (pinned.has(dir)) return
    pinned.add(dir)
    const config = read(path.join(dir, "config"))
    // A folder with its own config is a repository; a linked worktree's folder only has pointers.
    if (config !== undefined) {
      const hooks = path.join(dir, "hooks")
      if (!existsSync(hooks)) mkdirSync(hooks, { recursive: true })
      lock(hooks)
      lock(path.join(dir, "config"))
      if (/^\s*worktreeConfig\s*=\s*true/im.test(config) && !existsSync(path.join(dir, "config.worktree")))
        writeFileSync(path.join(dir, "config.worktree"), "")
      // Hooks and included files a config names can lie inside the project.
      for (const value of [...values(config, "hooksPath"), ...globalHooks]) lock(expand(value, checkout, home))
      for (const value of values(config, "path")) lock(expand(value, dir, home))
    }
    lock(path.join(dir, "config.worktree"))
    lock(path.join(dir, "gitdir"))
    const commondir = path.join(dir, "commondir")
    if (existsSync(commondir)) lock(commondir)
    else absent.add(commondir)

    const modules = path.join(dir, "modules")
    if (kind(modules) === "directory") {
      pinned.add(modules)
      const pending = [modules]
      while (pending.length > 0) {
        const current = pending.pop()!
        if (current !== modules && existsSync(path.join(current, "HEAD"))) {
          visit(current, checkout)
          continue
        }
        for (const entry of entries(current)) if (entry.isDirectory()) pending.push(path.join(current, entry.name))
      }
    }
    const worktrees = path.join(dir, "worktrees")
    if (kind(worktrees) === "directory") {
      pinned.add(worktrees)
      for (const entry of entries(worktrees)) if (entry.isDirectory()) visit(path.join(worktrees, entry.name), checkout)
    }
  }

  for (const root of roots) {
    for (const entry of find(root)) {
      const type = kind(entry)
      if (type === "directory") {
        visit(real(entry)!, path.dirname(entry))
        continue
      }
      if (type !== "file") continue
      lock(entry)
      const shared = external(entry)
      if (!shared) continue
      if (!roots.some((other) => beneath(other, shared))) writable.add(shared)
      visit(shared, path.dirname(entry))
    }
  }

  return {
    writable: [...writable],
    pinned: [...pinned],
    readonly: [...locked],
    absent: [...absent],
  }
}

/**
 * The folders between a writable root and each protected path. Protecting a path is not enough while a
 * folder above it can be renamed: the command would move it away and build a copy that is not protected.
 */
export function ancestors(paths: ReadonlyArray<string>, roots: ReadonlyArray<string>) {
  const found = new Set<string>()
  for (const target of paths) {
    for (let dir = path.dirname(target); dir !== path.dirname(dir); dir = path.dirname(dir)) {
      if (roots.some((root) => root !== dir && beneath(root, dir))) found.add(dir)
    }
  }
  return [...found]
}

const CONTROL = new Set(["config", "config.worktree", "commondir", "gitdir", "hooks"])

/** Whether a path is one of the protected places, judged by its name. Used for the file tools. */
export function isGitControlPath(target: string) {
  const parts = target.split(/[\\/]/).map((part) => part.toLowerCase())
  const start = parts.indexOf(".git")
  if (start === -1) return false
  const rest = parts.slice(start + 1)
  // `.git` itself may be a pointer file.
  if (rest.length === 0) return true
  if (rest[0] === "modules" || rest[0] === "worktrees") return rest.slice(2).some((part) => CONTROL.has(part))
  return CONTROL.has(rest[0]!)
}
