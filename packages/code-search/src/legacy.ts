import { createHash } from "node:crypto"
import { lstat, rm } from "node:fs/promises"
import { basename, isAbsolute, join, relative, sep } from "node:path"

/**
 * Data written by the old version for one workspace. Only entries with its exact names, inside this program's own
 * data folder and not reached through a link, are ever deleted. Everything else is only reported.
 */
export interface LegacyTarget {
  workspace: string
  /** The program's data folder. Nothing outside it is deleted. */
  dataDirectory: string
  /** This project's index folder, inside the data folder. */
  storageDir: string
  /** A LanceDB folder the person chose; it belongs to them, so it is never deleted from. */
  lancedbDirectory?: string
  /** True when Qdrant is the chosen store; the old collection is on their server and stays there. */
  qdrant?: boolean
}

export interface LegacyIndex {
  /** Old entries that `removeLegacyIndex` may delete. */
  removable: string[]
  /** Old data left in place, described for the person. */
  kept: string[]
}

/** The old version used the first 16 hex characters for store names and the whole hash for its cache file. */
function workspaceHash(workspace: string): string {
  return createHash("sha256").update(workspace).digest("hex")
}

function storeName(workspace: string): string {
  return `${basename(workspace)}-${workspaceHash(workspace).slice(0, 16)}`
}

export async function findLegacyIndex(target: LegacyTarget): Promise<LegacyIndex> {
  const own = [
    join(target.storageDir, "lancedb", storeName(target.workspace)),
    join(target.storageDir, `roo-index-cache-${workspaceHash(target.workspace)}.json`),
  ]
  const found: LegacyIndex = { removable: [], kept: [] }
  for (const path of own) {
    const reach = await reachOf(target.dataDirectory, path)
    if (reach === "direct") found.removable.push(path)
    if (reach === "unsafe") found.kept.push(`${path} (a link, or outside the data folder)`)
  }
  if (target.lancedbDirectory !== undefined) {
    const chosen = join(target.lancedbDirectory, storeName(target.workspace))
    if (await exists(chosen)) found.kept.push(`${chosen} (in your lancedb.directory)`)
  }
  // Not looked up on the server: it is only mentioned when other traces show there was an old index.
  if (target.qdrant && found.removable.length + found.kept.length > 0) {
    found.kept.push(`Qdrant collection ws-${workspaceHash(target.workspace).slice(0, 16)}`)
  }
  return found
}

export async function removeLegacyIndex(target: LegacyTarget): Promise<LegacyIndex> {
  // Looked up again right before deleting, so a link put there in the meantime is noticed.
  const found = await findLegacyIndex(target)
  // rm removes links found inside a folder without following them.
  for (const path of found.removable) await rm(path, { recursive: true, force: true })
  return found
}

/**
 * How a path is reached from the data folder: "direct" through real folders only, "unsafe" through a link or
 * from outside, "absent" when it is not there.
 */
async function reachOf(dataDirectory: string, path: string): Promise<"direct" | "unsafe" | "absent"> {
  const inside = relative(dataDirectory, path)
  if (inside === "" || inside === ".." || inside.startsWith(`..${sep}`) || isAbsolute(inside)) {
    return (await exists(path)) ? "unsafe" : "absent"
  }
  let current = dataDirectory
  for (const part of inside.split(sep)) {
    current = join(current, part)
    const info = await statIfPresent(current)
    if (info === undefined) return "absent"
    if (info.isSymbolicLink()) return (await exists(path)) ? "unsafe" : "absent"
  }
  return "direct"
}

async function exists(path: string): Promise<boolean> {
  return (await statIfPresent(path)) !== undefined
}

async function statIfPresent(path: string) {
  try {
    return await lstat(path)
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code
    if (code === "ENOENT" || code === "ENOTDIR") return undefined
    throw error
  }
}
