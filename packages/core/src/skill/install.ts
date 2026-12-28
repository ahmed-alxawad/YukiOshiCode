import fs from "node:fs/promises"
import { existsSync } from "node:fs"
import { spawn } from "node:child_process"
import path from "node:path"
import { childEnvironment } from "@yukioshi/util/child-env"
import * as SkillScan from "./scan.js"
import * as SkillRecord from "./record.js"

// Installing skills from git, folders and archives. A skill is only Markdown (SKILL.md plus files it
// references), so every source is treated as data: nothing in it is executed, git hooks are disabled,
// symlinks are removed (so a skill cannot point at files outside its folder), and the .git folder is
// dropped after cloning.

export const META = ".yukioshi-skill.json"
const OWN_FILES = SkillRecord.SKILL_OWN_FILES
const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/

export function isSafeName(name: string) {
  return NAME.test(name)
}
export const MAX_REPO_SIZE = 50 * 1024 * 1024 // 50 MB
const MAX_FILES = 2000
const ARCHIVE = /\.(zip|tar\.gz|tgz)$/i

export type InstalledSource = { url: string; name: string; skills: string[] }
export type Installed = InstalledSource & { directory: string }

export type Outcome = {
  source: string
  status: "installed" | "skipped" | "failed" | "found"
  name?: string
  skills: string[]
  reason?: string
  /** Set when a replaced copy had changes from the user, which were moved here instead of deleted. */
  backup?: SkillRecord.Backup
}

export type AddManyInput = {
  sources: string[]
  name?: string
  select?: string[]
  force?: boolean
  listOnly?: boolean
  /** Install folder that skill sources are written into (for example <config>/skills). */
  root: string
  /** Folder for user changes moved out of a replaced copy. Required when force replaces an installed skill. */
  backupRoot?: string
}

export function nameFromUrl(url: string) {
  const last = url.replace(/[\\/]+$/, "").split(/[\\/:]/).pop() ?? ""
  return last.replace(/\.git$/, "")
}

type Capture = { out: string; err: string; code: number }

function capture(cmd: string[], cwd: string, env?: NodeJS.ProcessEnv): Promise<Capture> {
  return new Promise((resolve, reject) => {
    // Without a given environment, the program gets the host's minus YukiOshi's own secrets.
    const child = spawn(cmd[0]!, cmd.slice(1), {
      cwd,
      env: env ?? childEnvironment(),
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    })
    let out = ""
    let err = ""
    child.stdout.setEncoding("utf8")
    child.stderr.setEncoding("utf8")
    child.stdout.on("data", (chunk: string) => (out += chunk))
    child.stderr.on("data", (chunk: string) => (err += chunk))
    child.on("error", reject)
    child.on("close", (code) => resolve({ out, err, code: code ?? 1 }))
  })
}

async function git(args: string[], cwd: string) {
  return capture(["git", ...args], cwd, {
    ...childEnvironment(),
    // No helper transports like ext::, no prompts.
    GIT_ALLOW_PROTOCOL: "file:git:http:https:ssh",
    GIT_TERMINAL_PROMPT: "0",
  })
}

export async function walk(dir: string, visit: (file: string, entry: import("node:fs").Dirent) => Promise<void>) {
  for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name)
    await visit(file, entry)
    if (entry.isDirectory()) await walk(file, visit)
  }
}

export function validateGitUrl(raw: string): string {
  const url = raw.trim()
  if (!url || url.startsWith("-")) throw new Error(`Not a git URL: ${raw}`)
  if (/^file:(?:\/\/)?/i.test(url)) throw new Error(`Git URLs cannot use the file:// protocol: ${raw}`)
  if (/[\s\r\n\x00-\x1f]/.test(url)) throw new Error(`Git URL cannot contain whitespace or control characters: ${raw}`)
  if (/:\/\/-/.test(url) || /@-/.test(url)) throw new Error(`Git URL host cannot start with '-': ${raw}`)
  return url
}

export async function dirSize(dir: string): Promise<number> {
  let total = 0
  await walk(dir, async (file, entry) => {
    if (entry.isFile()) {
      const s = await fs.stat(file).catch(() => undefined)
      if (s) total += s.size
    }
  })
  return total
}

type Found = { name: string; dir: string }

async function skillDirs(dir: string): Promise<Found[]> {
  const found: Found[] = []
  const realDir = await fs.realpath(dir).catch(() => dir)
  await walk(dir, async (file, entry) => {
    if (entry.isSymbolicLink() || !entry.isFile() || entry.name !== "SKILL.md") return
    const lstat = await fs.lstat(file).catch(() => undefined)
    if (!lstat || lstat.isSymbolicLink() || !lstat.isFile()) return
    const realFile = await fs.realpath(file).catch(() => undefined)
    if (!realFile || path.relative(realDir, realFile).startsWith("..")) return
    const text = await fs.readFile(file, "utf8")
    const match = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text)
    const declared = match ? /^name:\s*["']?([^"'\r\n]+?)["']?\s*$/m.exec(match[1]!)?.[1] : undefined
    if (declared && (declared.includes("/") || declared.includes("\\") || declared.includes("..") || !NAME.test(declared)))
      return
    const fallback = path.basename(path.dirname(file))
    if (!NAME.test(fallback)) return
    found.push({ name: declared ?? fallback, dir: path.dirname(file) })
  })
  return found
}

// An archive is checked from its listing before anything is extracted: no absolute paths, no "..",
// no links of any kind, and a cap on entry count and declared size.
export function checkArchiveListing(lines: { type: string; size: number; name: string }[]) {
  if (lines.length > MAX_FILES) throw new Error(`Archive has too many entries (max ${MAX_FILES})`)
  let total = 0
  for (const line of lines) {
    const name = line.name.replaceAll("\\", "/")
    if (name.startsWith("/") || /^[A-Za-z]:/.test(name) || name.split("/").includes(".."))
      throw new Error(`Archive entry escapes the target folder: ${line.name}`)
    if (line.type === "l" || line.type === "h") throw new Error(`Archive contains a link, which is not allowed: ${line.name}`)
    total += line.size
  }
  if (total > MAX_REPO_SIZE) throw new Error("Archive is too large (max 50 MB)")
}

// On Windows a bare "tar" can resolve to GNU tar from Git for Windows, which reads "C:\\x.tar" as host "C".
// Prefer the bsdtar that ships with Windows, and always pass the archive by relative name from its own folder.
const TAR = (() => {
  if (process.platform !== "win32") return "tar"
  const bsd = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe")
  return existsSync(bsd) ? bsd : "tar"
})()

// zipinfo (`unzip -Z`) puts the size in the 4th column. tar listings put the size right before the date.
export function listedSize(line: string, zipinfo: boolean) {
  const match = zipinfo
    ? /^\S+\s+\S+\s+\S+\s+(\d+)\s/.exec(line)
    : /\s(\d+)\s+(?:[A-Z][a-z]{2}\s+\d|\d{4}-\d\d-\d\d|\d{2}-[A-Z][a-z]{2}-)/.exec(line)
  return Number(match?.[1] ?? 0)
}

// Sizes in an archive's listing are only what its headers claim. Decompressing to a pipe and counting
// writes nothing to disk, so the real size is known (and capped) before extraction starts.
function checkStreamedSize(cmd: string[], cwd: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const child = spawn(cmd[0]!, cmd.slice(1), {
      cwd,
      env: childEnvironment(),
      stdio: ["ignore", "pipe", "ignore"],
      windowsHide: true,
    })
    let total = 0
    let tooLarge = false
    child.stdout.on("data", (chunk: Buffer) => {
      total += chunk.byteLength
      if (total > MAX_REPO_SIZE && !tooLarge) {
        tooLarge = true
        child.kill()
        reject(new Error("Archive is too large (max 50 MB)"))
      }
    })
    child.on("error", reject)
    child.on("close", (code) => {
      if (tooLarge) return
      if (code === 0) resolve()
      else reject(new Error(`Could not read archive: exit ${code}`))
    })
  })
}

async function extractArchive(fullPath: string, dest: string) {
  const file = path.basename(fullPath)
  const home = path.dirname(fullPath)
  const zip = /\.zip$/i.test(file)
  const useUnzip = zip && process.platform !== "win32"
  // Names come from the plain listing and types/sizes from the verbose one, so parsing does not depend on
  // GNU tar vs bsdtar vs unzip column layouts.
  const names = useUnzip
    ? await capture(["unzip", "-Z1", "--", file], home)
    : await capture([TAR, zip ? "-tf" : "-tzf", file], home)
  if (names.code !== 0) throw new Error(`Could not read archive: ${names.err.trim() || `exit ${names.code}`}`)
  const verbose = useUnzip
    ? await capture(["unzip", "-Z", "--", file], home)
    : await capture([TAR, zip ? "-tvf" : "-tzvf", file], home)
  if (verbose.code !== 0) throw new Error(`Could not read archive: ${verbose.err.trim() || `exit ${verbose.code}`}`)
  const nameList = names.out.split(/\r?\n/).filter((line) => line.length > 0)
  const detail = verbose.out.split(/\r?\n/).filter((line) => /^[-dlhrwxsc?][-rwxsStTl]{9}/.test(line))
  const lines = nameList.map((name, index) => {
    const d = detail[index]
    return { type: d?.[0] ?? "-", size: d ? listedSize(d, useUnzip) : 0, name }
  })
  for (const d of detail) if (/^[lh]/.test(d)) throw new Error(`Archive contains a link, which is not allowed: ${d}`)
  checkArchiveListing(lines)
  await checkStreamedSize(useUnzip ? ["unzip", "-p", "--", file] : [TAR, zip ? "-xOf" : "-xzOf", file], home)
  const out = path.join(dest, "repo")
  await fs.mkdir(out)
  const extracted = useUnzip
    ? await capture(["unzip", "-q", "--", file, "-d", out], home)
    : await capture([TAR, zip ? "-xf" : "-xzf", file, "--no-same-owner", "-C", out], home)
  if (extracted.code !== 0)
    throw new Error(`Could not extract archive: ${extracted.err.trim() || `exit ${extracted.code}`}`)
  return out
}

function isRemote(source: string) {
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(source) || /^[^\s/@]+@[^\s/]+:/.test(source)
}

async function isGitDir(dir: string) {
  const has = (name: string) => fs.stat(path.join(dir, name)).then(() => true, () => false)
  return (await has(".git")) || ((await has("HEAD")) && (await has("objects")))
}

// Shallow-clones a git repository into `<temp>/repo` with hooks and helper transports disabled.
export async function cloneRepo(source: string, temp: string): Promise<string> {
  const clone = path.join(temp, "repo")
  const result = await git(
    ["-c", "core.hooksPath=/dev/null", "clone", "--depth", "1", "--no-recurse-submodules", "--", validateGitUrl(source), clone],
    temp,
  )
  if (result.code !== 0) throw new Error(`git clone failed: ${result.err.trim() || `exit ${result.code}`}`)
  return clone
}

// Puts the source's files in `<temp>/repo` and returns that folder. Nothing is executed.
async function fetchSource(source: string, temp: string): Promise<string> {
  const clone = path.join(temp, "repo")
  const stat = isRemote(source) ? undefined : await fs.stat(source).catch(() => undefined)
  if (stat?.isFile()) {
    if (!ARCHIVE.test(source)) throw new Error("Not a supported archive (use .zip, .tar.gz or .tgz)")
    return extractArchive(path.resolve(source), temp)
  }
  if (stat?.isDirectory() && !(await isGitDir(source))) {
    let count = 0
    await walk(source, async (_file, entry) => {
      if (entry.isFile()) count++
    })
    if (count > MAX_FILES) throw new Error(`Folder has too many files (max ${MAX_FILES})`)
    if ((await dirSize(source)) > MAX_REPO_SIZE) throw new Error("Folder is too large (max 50 MB)")
    await fs.cp(source, clone, { recursive: true })
    return clone
  }
  if (!stat && !isRemote(source) && ARCHIVE.test(source)) throw new Error(`File not found: ${source}`)
  return cloneRepo(source, temp)
}

async function addOne(source: string, input: AddManyInput): Promise<Outcome> {
  const skills = input.root
  const name = input.name ?? nameFromUrl(source).replace(/\.(zip|tar\.gz|tgz)$/i, "")
  if (!input.listOnly && !NAME.test(name))
    throw new Error(`Invalid skill name "${name}"; use letters, digits, ".", "_" or "-" (pass --name)`)
  const target = path.join(skills, name)
  if (!input.listOnly) {
    const existing = await fs.stat(target).catch(() => undefined)
    const marked = existing && (await fs.stat(path.join(target, META)).catch(() => undefined))
    if (existing && !marked)
      throw new Error(`A folder named "${name}" exists that YukiOshi did not install; it will not be overwritten`)
    if (existing && !input.force)
      return {
        source,
        name,
        status: "skipped",
        skills: [],
        reason: `A skill source named "${name}" is already installed; remove it first (yukioshi skill remove ${name}) or use --force`,
      }
    if (existing && !input.backupRoot) throw new Error(`Replacing "${name}" needs a backup folder for the user's changes`)
  }

  await fs.mkdir(skills, { recursive: true })
  const temp = await fs.mkdtemp(path.join(path.dirname(skills), ".skill-install-"))
  // Set when the replaced copy could not be moved aside: it may hold the user's changes, so `finally` keeps it.
  let keepTemp = false
  try {
    const clone = await fetchSource(source, temp)
    await fs.rm(path.join(clone, ".git"), { recursive: true, force: true })
    await walk(clone, async (file, entry) => {
      if (entry.isSymbolicLink()) await fs.rm(file, { force: true, recursive: true })
    })
    if ((await dirSize(clone)) > MAX_REPO_SIZE) throw new Error("Repository is too large (max 50 MB)")

    const all = await skillDirs(clone)
    if (all.length === 0) throw new Error("This repository has no SKILL.md, so there is nothing to install")
    const wanted = input.select?.length ? new Set(input.select) : undefined
    const chosen = wanted
      ? all.filter((item) => wanted.has(item.name) || wanted.has(path.basename(item.dir)))
      : all
    const names = chosen.map((item) => item.name)
    if (input.listOnly) return { source, name, status: "found", skills: all.map((item) => item.name) }
    if (chosen.length === 0)
      return { source, name, status: "skipped", skills: [], reason: "none of the selected skills are in this source" }

    let dir = clone
    if (wanted && chosen.length < all.length) {
      const keep = new Set(chosen.map((item) => item.dir))
      const drop = all.filter((item) => !keep.has(item.dir))
      const hasKept = (folder: string) => [...keep].some((kept) => kept === folder || kept.startsWith(folder + path.sep))
      dir = path.join(temp, "selected")
      await fs.cp(clone, dir, {
        recursive: true,
        filter: (src) => {
          for (const item of drop) {
            if (src === path.join(item.dir, "SKILL.md") && hasKept(item.dir)) return false
            if (src === item.dir && !hasKept(item.dir)) return false
          }
          return true
        },
      })
    }
    // Scanned before anything is written into the install folder, so a refused skill leaves no files behind.
    const findings = await SkillScan.scanFolder(dir)
    if (findings.length > 0) throw new Error(SkillScan.describeFindings(findings))
    const meta: InstalledSource = { url: source, name, skills: names }
    await fs.writeFile(path.join(dir, META), JSON.stringify(meta, null, 2) + "\n")
    // The record of what was installed is written before the folder is moved into place.
    await SkillRecord.writeBaseline(dir, OWN_FILES)
    // The old copy is set aside first. It is only retired (deleted or backed up) once the new copy is in place.
    const old = path.join(temp, "old")
    const replacing = (await fs.stat(target).catch(() => undefined)) !== undefined
    if (replacing) await fs.rename(target, old)
    try {
      await fs.rename(dir, target)
    } catch (error) {
      if (replacing) await fs.rename(old, target)
      throw error
    }
    const backup = replacing
      ? await SkillRecord.retire(old, {
          backupRoot: input.backupRoot,
          baseline: await SkillRecord.readBaseline(old),
          label: name,
          ignore: OWN_FILES,
        }).catch((error: unknown) => {
          keepTemp = true
          throw new Error(`The new copy of ${name} is installed, but the old one could not be moved aside; it is still at ${old}: ${error instanceof Error ? error.message : String(error)}`)
        })
      : undefined
    return { source, name, status: "installed", skills: names, backup }
  } finally {
    if (!keepTemp) await fs.rm(temp, { recursive: true, force: true }).catch(() => {})
  }
}

// Installs many sources (git URLs, local folders, .zip/.tar.gz archives). One failing source never
// stops the others; each gets an outcome row.
export async function addMany(input: AddManyInput): Promise<Outcome[]> {
  for (const item of input.select ?? [])
    if (!NAME.test(item)) throw new Error(`Invalid skill name "${item}" in --select`)
  if (input.name && input.sources.length > 1) throw new Error("--name can only be used with a single source")
  const outcomes: Outcome[] = []
  for (const source of input.sources) {
    outcomes.push(
      await addOne(source, input).catch(
        (error): Outcome => ({
          source,
          status: "failed",
          skills: [],
          reason: error instanceof Error ? error.message : String(error),
        }),
      ),
    )
  }
  for (const item of input.select ?? [])
    if (!outcomes.some((outcome) => outcome.skills.includes(item)))
      outcomes.push({ source: `--select ${item}`, status: "failed", skills: [], reason: "skill not found in any source" })
  return outcomes
}

// Lists the sources installed in a folder. Only folders that carry the metadata file count.
export async function list(base: string): Promise<Installed[]> {
  const entries = await fs.readdir(base, { withFileTypes: true }).catch(() => [])
  const result: Installed[] = []
  for (const entry of entries) {
    if (!entry.isDirectory()) continue
    const directory = path.join(base, entry.name)
    const meta = await fs
      .readFile(path.join(directory, META), "utf8")
      .then((text) => JSON.parse(text) as InstalledSource)
      .catch(() => undefined)
    if (meta) result.push({ ...meta, directory })
  }
  return result.toSorted((a, b) => a.name.localeCompare(b.name))
}

// Only folders YukiOshi installed itself (marked by the metadata file) can be removed, so a typo
// can never delete a skill folder the user wrote by hand. Changes the user made are moved to `backupRoot`.
export async function remove(name: string, base: string, backupRoot: string): Promise<SkillRecord.Backup | undefined> {
  if (!NAME.test(name)) throw new Error(`Invalid skill name "${name}"`)
  const directory = path.join(base, name)
  const marked = await fs.stat(path.join(directory, META)).catch(() => undefined)
  if (!marked) throw new Error(`No installed skill source named "${name}"; see yukioshi skill list`)
  return SkillRecord.retire(directory, {
    backupRoot,
    baseline: await SkillRecord.readBaseline(directory),
    label: name,
    ignore: OWN_FILES,
  })
}
