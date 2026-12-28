// Adapted from YukiOshi Code, commit d8dbcdc2c6ed299074d1d71f8e70f91d53fe1ceb (MIT License), for OpenCode 2.6.7.
// Git worktree identity handling follows Kilo Code's packages/kilo-memory (MIT License).
import { createHash } from "node:crypto"
import { readFileSync, realpathSync, statSync } from "node:fs"
import path from "node:path"
import { MemorySlug } from "./slug.js"
import type { MemorySchema } from "./schema.js"

export namespace MemoryPaths {
  export type Ctx = {
    directory: string
    /** Canonical project root from Location; stable across its worktrees. */
    canonical?: string
  }

  export type Files = {
    root: string
    project: string
    environment: string
    corrections: string
  }

  function base(ctx: Ctx) {
    return ctx.canonical ?? ctx.directory
  }

  function stat(file: string) {
    try {
      return statSync(file)
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined
      throw error
    }
  }

  function read(file: string) {
    try {
      return readFileSync(file, "utf8").trim()
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined
      throw error
    }
  }

  function checkout(dir: string) {
    return path.basename(dir) === ".git" ? path.dirname(dir) : undefined
  }

  function common(dir: string) {
    const text = read(path.join(dir, "commondir"))
    return text ? path.resolve(dir, text) : dir
  }

  function project(dir: string) {
    const dot = path.join(dir, ".git")
    const info = stat(dot)
    if (!info) return dir
    if (info.isDirectory()) return checkout(common(dot)) ?? dir
    if (!info.isFile()) return dir
    const text = read(dot)
    const match = text?.match(/^gitdir:\s*(.+)$/m)
    if (!match?.[1]) return dir
    const git = path.resolve(dir, match[1])
    if (!belongs(dot, git)) return dir
    return checkout(common(git)) ?? dir
  }

  function belongs(dot: string, git: string) {
    const back = read(path.join(git, "gitdir"))
    if (!back) return false
    return canon(path.resolve(git, back)) === canon(dot)
  }

  function canon(dir: string) {
    const resolved = path.resolve(dir)
    try {
      return realpathSync(resolved)
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return resolved
      throw error
    }
  }

  export function identity(ctx: Ctx) {
    const root = canon(project(base(ctx)))
    const display = MemorySlug.safe(path.basename(root), { max: MemorySlug.max.label, fallback: "project" })
    const hash = createHash("sha1").update(root).digest("hex").slice(0, 12)
    return `${display}-${hash}`
  }

  export function root(ctx: Ctx, dataDir: string) {
    return path.join(dataDir, "memory", identity(ctx))
  }

  /** Directory holding an agent's memory. User memory is shared; project memory stays in the checkout. */
  export function agentRoot(ctx: Ctx, scope: "user" | "project", agent: string, dataDir: string) {
    const name = MemorySlug.safe(agent, { max: MemorySlug.max.label, fallback: "agent", lower: true })
    return scope === "user"
      ? path.join(dataDir, "agent-memory", name)
      : path.join(base(ctx), ".yukioshi", "agent-memory", name)
  }

  export function files(root: string): Files {
    return {
      root,
      project: path.join(root, "project.md"),
      environment: path.join(root, "environment.md"),
      corrections: path.join(root, "corrections.md"),
    }
  }

  export function source(root: string, name: MemorySchema.Source) {
    const paths = files(root)
    if (name === "project.md") return paths.project
    if (name === "environment.md") return paths.environment
    return paths.corrections
  }
}
