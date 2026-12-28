import { execFile } from "node:child_process"
import fs from "node:fs/promises"
import path from "node:path"
import { promisify } from "node:util"
import { internalGitArgs } from "@yukioshi/core/git-internal"
import { gitExecutable } from "@yukioshi/core/util/git-executable"
import { oneLine } from "./support/terminal"

const execGit = promisify(execFile)

/** Branches that YukiOshi makes for its worktrees; anything else in the repository is not ours to delete. */
export const BRANCH_PREFIX = "yukioshi/"

export interface PruneFacts {
  readonly name: string
  /** The branch checked out in the worktree; undefined when the worktree is detached. */
  readonly branch?: string
  /** Lines of `git status --short`, untracked files included. */
  readonly changedLines: number
  /** Lines of `git status --ignored --short` that are ignored files; `git worktree remove` deletes these too. */
  readonly ignoredLines: number
  /** Commits on the worktree's branch that the current branch does not have. */
  readonly commitsNotOnCurrent: number
  /** `git worktree lock` was used on it. */
  readonly locked?: boolean
  /** A running session works in it, or a process has its current folder there. */
  readonly inUse?: boolean
}

export type PruneDecision = { readonly remove: true } | { readonly remove: false; readonly reason: string }

/**
 * Whether a worktree can be removed with no work lost. Keeps it unless YukiOshi made it, its tree is clean, and
 * every commit on its branch is already on the current branch. When in doubt the answer is keep.
 */
export function decidePrune(facts: PruneFacts): PruneDecision {
  if (facts.locked) return keep("locked")
  if (facts.inUse) return keep("something is running in it")
  if (facts.branch === undefined) return keep("detached HEAD, so its commits have no branch")
  if (!facts.branch.startsWith(BRANCH_PREFIX)) return keep(`branch ${facts.branch} was not made by YukiOshi`)
  if (facts.changedLines > 0) return keep("uncommitted or untracked changes")
  if (facts.ignoredLines > 0) return keep("ignored files that removing the worktree would delete")
  if (facts.commitsNotOnCurrent > 0) return keep(`${facts.commitsNotOnCurrent} commits on ${facts.branch} not on your current branch`)
  return { remove: true }
}

function keep(reason: string): PruneDecision {
  return { remove: false, reason }
}

/** Reads the facts `decidePrune` needs from git. A failing git call counts as unknown, which keeps the worktree. */
export async function gatherPruneFacts(input: { name: string; directory: string; current: string }): Promise<PruneFacts> {
  const lines = async (args: string[], cwd: string) => {
    const result = await execGit(gitExecutable(), internalGitArgs(args), { cwd }).catch(() => undefined)
    if (!result) return undefined
    return result.stdout.split("\n").filter((line) => line.trim() !== "")
  }
  const head = await lines(["rev-parse", "--abbrev-ref", "HEAD"], input.directory)
  const branch = head?.[0] === "HEAD" ? undefined : head?.[0]
  // --untracked-files=all: a user's status.showUntrackedFiles=no must not hide files that removal would delete.
  const changed = await lines(["status", "--short", "--untracked-files=all"], input.directory)
  const ignored = await lines(["status", "--ignored", "--short", "--untracked-files=all"], input.directory)
  const ahead = branch ? await lines(["rev-list", "--count", `HEAD..${branch}`], input.current) : []
  const ignoredCount = ignored === undefined ? Number.POSITIVE_INFINITY : ignored.filter((line) => line.startsWith("!!")).length
  // Unknown counts as work: a git call that fails keeps the worktree.
  const commitsNotOnCurrent = ahead === undefined ? Number.POSITIVE_INFINITY : Number(ahead[0] ?? "0")
  return {
    name: input.name,
    branch,
    changedLines: changed === undefined ? Number.POSITIVE_INFINITY : changed.length,
    ignoredLines: ignoredCount,
    commitsNotOnCurrent: Number.isNaN(commitsNotOnCurrent) ? Number.POSITIVE_INFINITY : commitsNotOnCurrent,
  }
}

/** The main worktree's folder, which prune never touches; undefined when git cannot say. */
export async function mainWorktree(cwd: string): Promise<string | undefined> {
  const result = await execGit(gitExecutable(), internalGitArgs(["worktree", "list", "--porcelain"]), { cwd }).catch(() => undefined)
  const first = result?.stdout.split("\n").find((line) => line.startsWith("worktree "))
  return first?.slice("worktree ".length)
}

/** The worktrees prune may remove, and the ones it keeps with a reason. Names are safe to print. */
export async function planPrune(input: {
  items: readonly { directory: string }[]
  cwd: string
  /** The folder YukiOshi puts its worktrees in. One elsewhere is the user's, whatever its branch is called. */
  root: string
  /** Folders of running sessions; "unknown" when the server could not say, which keeps everything. */
  busy: readonly string[] | "unknown"
}): Promise<{ candidates: { name: string; directory: string; branch: string }[]; kept: string[] }> {
  const candidates: { name: string; directory: string; branch: string }[] = []
  const kept: string[] = []
  const main = await mainWorktree(input.cwd)
  const locked = await Promise.all((await lockedWorktrees(input.cwd)).map(realPath))
  const root = await realPath(input.root)
  const running = input.busy === "unknown" ? [] : await Promise.all([...input.busy, ...(await processFolders())].map(realPath))
  for (const item of input.items) {
    const name = oneLine(path.basename(item.directory))
    // The main checkout is the project itself, and the folder the command runs in is in use: neither is pruned.
    // Symlinks are resolved first, so a link to either of them is recognised too.
    if (await sameFolder(item.directory, main)) continue
    if (await sameFolder(item.directory, input.cwd)) {
      kept.push(`Kept ${name}: it is the folder you are running prune from`)
      continue
    }
    const directory = await realPath(item.directory)
    if (!inside(directory, root)) {
      kept.push(`Kept ${name}: YukiOshi did not make it (it is not in ${oneLine(input.root)})`)
      continue
    }
    const facts = {
      ...(await gatherPruneFacts({ name, directory: item.directory, current: input.cwd })),
      locked: locked.includes(directory),
      inUse: input.busy === "unknown" || running.some((folder) => folder === directory || inside(folder, directory)),
    }
    const decision = decidePrune(facts)
    if (decision.remove && facts.branch !== undefined) candidates.push({ name, directory: item.directory, branch: oneLine(facts.branch) })
    else if (!decision.remove) kept.push(`Kept ${name}: ${decision.reason}`)
  }
  return { candidates, kept }
}

const realPath = (file: string) => fs.realpath(file).catch(() => path.resolve(file))

function inside(file: string, folder: string) {
  const relative = path.relative(folder, file)
  return relative !== "" && relative !== ".." && !relative.startsWith(".." + path.sep) && !path.isAbsolute(relative)
}

/** The worktrees `git worktree lock` holds. */
async function lockedWorktrees(cwd: string): Promise<string[]> {
  const result = await execGit(gitExecutable(), internalGitArgs(["worktree", "list", "--porcelain"]), { cwd }).catch(() => undefined)
  return (result?.stdout.split("\n\n") ?? []).flatMap((block) => {
    const lines = block.split("\n")
    const worktree = lines.find((line) => line.startsWith("worktree "))
    return worktree && lines.some((line) => line === "locked" || line.startsWith("locked "))
      ? [worktree.slice("worktree ".length)]
      : []
  })
}

/** The current folders of the processes this user can see (Linux): a job, an editor or a shell still in a worktree. */
async function processFolders(): Promise<string[]> {
  if (process.platform !== "linux") return []
  const ids = (await fs.readdir("/proc").catch(() => [])).filter((name) => /^\d+$/.test(name))
  const folders = await Promise.all(ids.map((id) => fs.readlink(`/proc/${id}/cwd`).catch(() => undefined)))
  return folders.filter((folder): folder is string => folder !== undefined)
}

/** Whether two paths are the same folder once symlinks are resolved; a path that cannot be resolved is compared as written. */
async function sameFolder(a: string, b: string | undefined): Promise<boolean> {
  if (b === undefined) return false
  const real = (file: string) => fs.realpath(file).catch(() => file)
  return (await real(a)) === (await real(b))
}
