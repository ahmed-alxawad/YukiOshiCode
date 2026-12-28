import { createHash, randomBytes } from "node:crypto"
import fs from "node:fs/promises"
import path from "node:path"

// What YukiOshi installed, file by file. Install writes a record (a SHA-256 per file); a later remove or replace
// compares the folder with it. Whatever was added or changed since, and every file when there is no record, is the
// user's, so the whole folder is moved to a backup folder instead of being deleted. Symbolic links count as files
// but are never followed: only their target text is hashed.

export const BASELINE = ".yukioshi-skill-baseline.json"
// Top-level files a skill folder carries that are not part of the skill (see install.ts META).
export const SKILL_OWN_FILES: ReadonlySet<string> = new Set([".yukioshi-skill.json", BASELINE])

export type Tree = Readonly<Record<string, string>>
export type Backup = { readonly path: string; readonly files: readonly string[] }

const sha = (data: Buffer | string) => createHash("sha256").update(data).digest("hex")

// A folder as a map of relative path to SHA-256. `ignore` lists top-level names that are not part of the folder.
export async function hashTree(dir: string, ignore: ReadonlySet<string> = new Set()): Promise<Record<string, string>> {
  const tree: Record<string, string> = {}
  const visit = async (folder: string, prefix: string) => {
    for (const entry of await fs.readdir(folder, { withFileTypes: true })) {
      if (prefix === "" && ignore.has(entry.name)) continue
      const relative = prefix + entry.name
      const file = path.join(folder, entry.name)
      if (entry.isSymbolicLink()) tree[relative] = sha("symlink\0" + (await fs.readlink(file)))
      else if (entry.isDirectory()) await visit(file, relative + "/")
      else if (entry.isFile()) tree[relative] = sha(await fs.readFile(file))
    }
  }
  await visit(dir, "")
  return tree
}

// Paths that were added, removed or changed between two trees, sorted.
export function differences(from: Tree, to: Tree): string[] {
  const paths = new Set([...Object.keys(from), ...Object.keys(to)])
  return [...paths].filter((item) => from[item] !== to[item]).sort()
}

export async function writeBaseline(dir: string, ignore: ReadonlySet<string> = SKILL_OWN_FILES) {
  await fs.writeFile(path.join(dir, BASELINE), JSON.stringify(await hashTree(dir, ignore), null, 2) + "\n")
}

// Undefined when the folder has no baseline (installed before update tracking, or by hand).
export async function readBaseline(dir: string): Promise<Tree | undefined> {
  const text = await fs.readFile(path.join(dir, BASELINE), "utf8").catch(() => undefined)
  if (text === undefined) return undefined
  try {
    const parsed: unknown = JSON.parse(text)
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Tree) : undefined
  } catch {
    return undefined
  }
}

async function exists(file: string) {
  return fs.lstat(file).then(
    () => true,
    () => false,
  )
}

// A name that is not taken yet. The random part keeps two removals in the same second apart.
async function freshName(root: string, label: string) {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-")
  for (;;) {
    const dest = path.join(root, `${label}-${stamp}-${randomBytes(4).toString("hex")}`)
    if (!(await exists(dest))) return dest
  }
}

// Renames when it can. Across devices the copy must succeed before the original is deleted.
async function moveFolder(from: string, to: string) {
  try {
    await fs.rename(from, to)
    return
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EXDEV") throw error
  }
  await fs.cp(from, to, { recursive: true, errorOnExist: true, force: false })
  await fs.rm(from, { recursive: true, force: true })
}

// Removes a folder YukiOshi installed. Unchanged installs are deleted; otherwise the whole folder is moved into
// `backupRoot` under a new, time-stamped name and the names of the user's files are returned. Nothing is overwritten.
export async function retire(
  folder: string,
  input: { backupRoot: string | undefined; baseline: Tree | undefined; label: string; ignore?: ReadonlySet<string> },
): Promise<Backup | undefined> {
  const current = await hashTree(folder, input.ignore)
  const files = input.baseline ? differences(input.baseline, current) : Object.keys(current).sort()
  if (files.length === 0) {
    await fs.rm(folder, { recursive: true, force: true })
    return undefined
  }
  if (!input.backupRoot) throw new Error(`${input.label} has changes that must be kept, but no backup folder was given`)
  await fs.mkdir(input.backupRoot, { recursive: true })
  const dest = await freshName(input.backupRoot, input.label)
  await moveFolder(folder, dest)
  return { path: dest, files }
}
