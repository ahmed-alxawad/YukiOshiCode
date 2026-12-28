import fs from "node:fs/promises"
import path from "node:path"
import * as SkillInstall from "@yukioshi/core/skill/install"

// Upkeep of the user's own global skills: pin, unpin, archive and restore. Nothing is deleted or overwritten.
// An archived skill is moved (renamed) into `<config>/skill-archive`, which is beside the skill folder the loader
// reads, not inside it. Only a real folder directly under `<config>/skills` is touched: bundled, project and
// unknown skills are refused. Pins are kept in a list in the data folder, so `skill remove` can refuse a pinned skill.

export const PINS_FILE = "skill-pins.json"
export const ARCHIVE_DIR = "skill-archive"

export type UpkeepPaths = { readonly skills: string; readonly archive: string; readonly pins: string }

export function upkeepPaths(global: { readonly config: string; readonly data: string }): UpkeepPaths {
  return {
    skills: path.join(global.config, "skills"),
    archive: path.join(global.config, ARCHIVE_DIR),
    pins: path.join(global.data, PINS_FILE),
  }
}

function assertName(name: string) {
  if (!SkillInstall.isSafeName(name))
    throw new Error(`Invalid skill name "${name}": use letters, digits, ".", "_" or "-" only, with no path separators`)
}

async function exists(file: string) {
  return (await fs.lstat(file).catch(() => undefined)) !== undefined
}

// The skill must be a real folder directly under the global skills folder. Symbolic links are refused, so the
// folder cannot point at files outside it.
export async function globalSkillDirectory(name: string, skills: string): Promise<string> {
  assertName(name)
  const directory = path.join(skills, name)
  const stat = await fs.lstat(directory).catch(() => undefined)
  if (stat?.isSymbolicLink()) throw new Error(`${name} is a symbolic link, so it is refused`)
  if (!stat?.isDirectory())
    throw new Error(`${name} is not one of your global skills (${skills}). Bundled, project and unknown skills cannot be changed here.`)
  return directory
}

// A missing file means no pins. A file that is not a list of names is an error, never silently replaced.
export async function readPins(file: string): Promise<string[]> {
  const text = await fs.readFile(file, "utf8").catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return undefined
    throw error
  })
  if (text === undefined) return []
  const value: unknown = JSON.parse(text)
  if (!Array.isArray(value) || !value.every((item) => typeof item === "string"))
    throw new Error(`${file} is not a list of skill names; fix or remove it first`)
  return [...new Set(value)].sort()
}

async function writePins(file: string, names: readonly string[]) {
  await fs.mkdir(path.dirname(file), { recursive: true })
  // Written beside the file and renamed over it, so an interrupted write never leaves a half-written list.
  const temp = `${file}.${process.pid}.tmp`
  await fs.writeFile(temp, JSON.stringify([...new Set(names)].sort(), null, 2) + "\n")
  await fs.rename(temp, file)
}

export async function pinSkill(name: string, paths: UpkeepPaths): Promise<"pinned" | "already pinned"> {
  await globalSkillDirectory(name, paths.skills)
  const pins = await readPins(paths.pins)
  if (pins.includes(name)) return "already pinned"
  await writePins(paths.pins, [...pins, name])
  return "pinned"
}

// Unpinning does not need the folder to exist, so a pin left behind by a deleted folder can still be cleared.
export async function unpinSkill(name: string, paths: UpkeepPaths): Promise<"unpinned" | "not pinned"> {
  assertName(name)
  const pins = await readPins(paths.pins)
  if (!pins.includes(name)) return "not pinned"
  await writePins(paths.pins, pins.filter((item) => item !== name))
  return "unpinned"
}

export async function assertNotPinned(name: string, paths: UpkeepPaths) {
  if ((await readPins(paths.pins)).includes(name))
    throw new Error(`${name} is pinned, so it cannot be archived or removed. Unpin it first (yukioshi skill unpin ${name}).`)
}

// Moves the skill folder into the archive as `<name>-<time>`. Returns where it went.
export async function archiveSkill(name: string, paths: UpkeepPaths, now = Date.now()): Promise<string> {
  const directory = await globalSkillDirectory(name, paths.skills)
  await assertNotPinned(name, paths)
  const target = path.join(paths.archive, `${name}-${now}`)
  if (await exists(target)) throw new Error(`${target} already exists, so nothing was moved`)
  await fs.mkdir(paths.archive, { recursive: true })
  await fs.rename(directory, target)
  return target
}

// Moves the newest archived copy of the skill back into the global skills folder. An existing folder with that
// name is never replaced.
export async function restoreSkill(name: string, paths: UpkeepPaths): Promise<string> {
  assertName(name)
  const entries = await fs.readdir(paths.archive, { withFileTypes: true }).catch(() => [])
  const copies = entries
    .filter((entry) => entry.isDirectory() && entry.name.startsWith(`${name}-`) && /^\d+$/.test(entry.name.slice(name.length + 1)))
    .map((entry) => ({ name: entry.name, at: Number(entry.name.slice(name.length + 1)) }))
    .sort((a, b) => b.at - a.at)
  const latest = copies[0]
  if (!latest) throw new Error(`No archived skill named ${name} in ${paths.archive}`)
  const target = path.join(paths.skills, name)
  if (await exists(target)) throw new Error(`${target} already exists, so nothing was restored; rename or remove it first`)
  await fs.mkdir(paths.skills, { recursive: true })
  await fs.rename(path.join(paths.archive, latest.name), target)
  return target
}
