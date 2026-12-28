// Builds the backup archive: one gzipped JSON document whose file contents are base64.
import fs from "node:fs/promises"
import path from "node:path"
import zlib from "node:zlib"
import { Redact } from "@yukioshi/core/redact"
import {
  CONFIG_FOLDERS,
  CONFIG_SETTINGS,
  DATA_FILES,
  FORMAT,
  MAX_FILE_BYTES,
  MAX_FILES,
  MAX_TOTAL_BYTES,
  VERSION,
  type Area,
  type Kind,
  type Roots,
} from "./layout"
import { warnSecretOutsideProfile } from "@yukioshi/util/win-private"
import { scrub } from "./secrets"

export interface Entry {
  area: Area
  path: string
  type: "file"
  kind: Kind
  encoding: "base64"
  data: string
}

export interface Omitted {
  area: Area
  path: string
  reason: string
}

export interface Report {
  included: string[]
  masked: number
  left: number
  omitted: Omitted[]
  // Names in the config and data folders that are not on the allow list.
  leftOut: { area: Area; name: string }[]
}

export async function collect(roots: Roots): Promise<{ entries: Entry[]; report: Report }> {
  const entries: Entry[] = []
  const report: Report = { included: [], masked: 0, left: 0, omitted: [], leftOut: [] }
  let total = 0

  const add = (area: Area, rel: string, bytes: Buffer, kind: Kind) => {
    if (entries.length >= MAX_FILES || total + bytes.length > MAX_TOTAL_BYTES) {
      report.omitted.push({ area, path: rel, reason: "over the backup size or count limit" })
      return
    }
    total += bytes.length
    entries.push({ area, path: rel, type: "file", kind, encoding: "base64", data: bytes.toString("base64") })
    report.included.push(`${area} ${rel}`)
  }

  const omit = (area: Area, rel: string, reason: string) => report.omitted.push({ area, path: rel, reason })

  const settings = async (area: Area, root: string, rel: string) => {
    const file = path.join(root, rel)
    const info = await fs.lstat(file).catch(() => undefined)
    if (!info) return
    if (info.isSymbolicLink()) return omit(area, rel, "symbolic link")
    if (!info.isFile()) return omit(area, rel, "not a regular file")
    if (info.size > MAX_FILE_BYTES) return omit(area, rel, "larger than the file limit")
    let parsed: unknown
    try {
      parsed = Bun.JSONC.parse(await fs.readFile(file, "utf8"))
    } catch {
      // Without a parse the secrets in it cannot be masked, so the whole file is left out.
      return omit(area, rel, "not valid JSON or JSONC, so its secrets cannot be masked")
    }
    const clean = scrub(parsed)
    report.masked += clean.masked
    report.left += clean.left
    add(area, rel, Buffer.from(JSON.stringify(clean.value, null, 2) + "\n"), "settings")
  }

  const folder = async (root: string, rel: string) => {
    const dir = path.join(root, rel)
    const children = await fs.readdir(dir, { withFileTypes: true }).catch(() => [])
    for (const child of children) {
      const name = `${rel}/${child.name}`
      if (child.isSymbolicLink()) {
        omit("config", name, "symbolic link")
      } else if (child.isDirectory()) {
        await folder(root, name)
      } else if (child.isFile()) {
        const file = path.join(root, name)
        const info = await fs.stat(file)
        if (info.size > MAX_FILE_BYTES) {
          omit("config", name, "larger than the file limit")
          continue
        }
        const bytes = await fs.readFile(file)
        if (bytes.includes(0)) {
          add("config", name, bytes, "binary")
          continue
        }
        const text = bytes.toString("utf8")
        const masked = Redact.mask(text)
        if (masked !== text) report.masked++
        add("config", name, Buffer.from(masked), "text")
      } else {
        omit("config", name, "not a regular file")
      }
    }
  }

  for (const rel of CONFIG_SETTINGS) await settings("config", roots.config, rel)
  for (const rel of DATA_FILES) await settings("data", roots.data, rel)
  for (const rel of CONFIG_FOLDERS) await folder(roots.config, rel)

  const configNames = await fs.readdir(roots.config).catch(() => [] as string[])
  for (const name of configNames) {
    if (!CONFIG_SETTINGS.includes(name) && !CONFIG_FOLDERS.includes(name)) report.leftOut.push({ area: "config", name })
  }
  const dataNames = await fs.readdir(roots.data).catch(() => [] as string[])
  for (const name of dataNames) {
    if (!DATA_FILES.includes(name)) report.leftOut.push({ area: "data", name })
  }
  return { entries, report }
}

export function encode(entries: Entry[], now: Date): Buffer {
  const document = { format: FORMAT, version: VERSION, created: now.toISOString(), entries }
  return zlib.gzipSync(Buffer.from(JSON.stringify(document)))
}

// Creates the file private to the user and never replaces an existing one (flag wx).
export async function writeBackup(file: string, bytes: Buffer): Promise<void> {
  warnSecretOutsideProfile(file)
  await fs.mkdir(path.dirname(file), { recursive: true, mode: 0o700 })
  const handle = await fs.open(file, "wx", 0o600)
  try {
    await handle.writeFile(bytes)
  } finally {
    await handle.close()
  }
}

export function defaultBackupFile(roots: Roots, now: Date): string {
  const stamp = now.toISOString().replace(/[:.]/g, "-")
  return path.join(roots.state, "backups", `yukioshi-backup-${stamp}.json.gz`)
}
