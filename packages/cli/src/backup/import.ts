// Reads and applies a backup archive. The archive is untrusted: only allow-listed regular files with plain relative
// paths are kept, and nothing is written over an existing file without the user's confirmation.
import fs from "node:fs/promises"
import path from "node:path"
import zlib from "node:zlib"
import { ConfigMarkdown } from "@yukioshi/core/config/markdown"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { oneLine } from "../support/terminal"
import {
  FORMAT,
  MAX_ARCHIVE_BYTES,
  MAX_FILE_BYTES,
  MAX_FILES,
  MAX_TOTAL_BYTES,
  VERSION,
  allowed,
  isSettingsFile,
  pathProblem,
  rootOf,
  targetProblem,
  type Area,
  type Kind,
  type Roots,
} from "./layout"
import { isObject, restoreSecrets, scrub, sensitiveTopKeys } from "./secrets"
import type { Entry } from "./create"

export interface Rejected {
  area: string
  path: string
  reason: string
}

export interface Archive {
  entries: Entry[]
  rejected: Rejected[]
}

// Throws for a file that is not a backup or breaks a whole-archive limit. A single bad entry is only listed.
export function readArchive(gz: Buffer): Archive {
  if (gz.length > MAX_ARCHIVE_BYTES) throw new Error("the backup file is larger than the size limit")
  let document: unknown
  try {
    document = JSON.parse(zlib.gunzipSync(gz, { maxOutputLength: MAX_ARCHIVE_BYTES }).toString("utf8"))
  } catch {
    throw new Error("not a yukioshi backup (it cannot be unpacked, or it is larger than the limit)")
  }
  if (!isObject(document) || document.format !== FORMAT || document.version !== VERSION || !Array.isArray(document.entries))
    throw new Error("not a yukioshi backup of a supported version")
  if (document.entries.length > MAX_FILES) throw new Error("the backup holds more files than the limit")

  const entries: Entry[] = []
  const rejected: Rejected[] = []
  const seen = new Set<string>()
  let total = 0
  for (const raw of document.entries) {
    const item = isObject(raw) ? raw : {}
    const area = String(item.area)
    const rel = typeof item.path === "string" ? item.path : "?"
    const refuse = (reason: string) => rejected.push({ area, path: rel, reason })
    if (item.area !== "config" && item.area !== "data") {
      refuse("unknown folder")
      continue
    }
    const problem = pathProblem(item.path)
    if (problem) {
      refuse(problem)
      continue
    }
    if (!allowed(item.area, rel)) {
      refuse("not on the backup allow list")
      continue
    }
    if (item.type !== "file") {
      refuse("not a regular file (links and other entries are refused)")
      continue
    }
    const kindOk =
      (item.kind === "settings" && isSettingsFile(item.area, rel)) ||
      ((item.kind === "text" || item.kind === "binary") && !isSettingsFile(item.area, rel))
    if (!kindOk || item.encoding !== "base64" || typeof item.data !== "string" || !/^[A-Za-z0-9+/]*={0,2}$/.test(item.data)) {
      refuse("unknown kind or encoding")
      continue
    }
    const size = Buffer.from(item.data, "base64").length
    if (size > MAX_FILE_BYTES) {
      refuse("larger than the file limit")
      continue
    }
    total += size
    if (total > MAX_TOTAL_BYTES) throw new Error("the backup is larger than the size limit")
    const key = `${item.area}\0${rel}`
    if (seen.has(key)) throw new Error(`the backup lists ${oneLine(rel)} twice`)
    seen.add(key)
    entries.push({ area: item.area, path: rel, type: "file", kind: item.kind as Kind, encoding: "base64", data: item.data })
  }
  return { entries, rejected }
}

export type State = "create" | "same" | "differs" | "rejected"

export interface Item {
  area: Area
  path: string
  state: State
  reason?: string
  // Top-level keys (or "whole file") that need the user's own confirmation before they are written.
  sensitive: string[]
}

const WHOLE = "whole file"

const isUtf8Text = (bytes: Buffer) => !bytes.includes(0)

const HARMLESS_AGENT_KEYS = new Set(["name", "description", "model", "mode", "color", "hidden", "steps"])

function needsConfirmation(file: string, text: string) {
  if (ConfigUntrusted.runsShell(text)) return true
  if (!file.startsWith("agents/") || !file.endsWith(".md")) return false
  const parsed = ConfigMarkdown.parseOption(text)
  return !parsed || Object.keys(parsed.data).some((key) => !HARMLESS_AGENT_KEYS.has(key))
}

// Works out what each entry would do, without writing anything.
export async function plan(archive: Archive, roots: Roots): Promise<Item[]> {
  const items: Item[] = archive.entries.map((entry) => ({ area: entry.area, path: entry.path, state: "same", sensitive: [] }))
  for (const [index, entry] of archive.entries.entries()) {
    const item = items[index]!
    const root = rootOf(roots, entry.area)
    const lstat = (file: string) => fs.lstat(file).catch(() => undefined)
    const problem = await targetProblem(lstat, root, entry.path)
    if (problem) {
      Object.assign(item, { state: "rejected", reason: problem })
      continue
    }
    const bytes = Buffer.from(entry.data, "base64")
    const info = await lstat(path.join(root, entry.path))
    if (info && !info.isFile()) {
      Object.assign(item, { state: "rejected", reason: "a folder or special file is in the way" })
      continue
    }
    const local = info ? await fs.readFile(path.join(root, entry.path)) : undefined

    if (entry.kind === "settings") {
      let incoming: unknown
      try {
        incoming = scrub(Bun.JSONC.parse(bytes.toString("utf8"))).value
      } catch {
        item.sensitive = [WHOLE]
      }
      if (incoming !== undefined) {
        item.sensitive = isObject(incoming) ? sensitiveTopKeys(incoming) : [WHOLE]
      }
      if (!local) {
        item.state = "create"
      } else {
        let same = false
        try {
          same = incoming !== undefined && Bun.deepEquals(scrub(Bun.JSONC.parse(local.toString("utf8"))).value, incoming)
        } catch {
          same = false
        }
        item.state = same ? "same" : "differs"
      }
    } else {
      const text = isUtf8Text(bytes) ? bytes.toString("utf8") : undefined
      // A command that can run a shell line, or an agent that sets more than how it looks, needs the user's own yes.
      if (text !== undefined && needsConfirmation(entry.path, text)) item.sensitive = [WHOLE]
      if (!local) item.state = "create"
      else item.state = local.equals(bytes) ? "same" : "differs"
    }
  }
  return items
}

export interface Prompter {
  // false without a terminal: every question then gets no, and the item is kept or skipped and named.
  interactive: boolean
  confirm(question: string): Promise<boolean>
}

export interface Outcome {
  area: string
  path: string
  action: "created" | "replaced" | "kept" | "skipped" | "same" | "refused"
  note?: string
}

const stamp = (now: Date) => now.toISOString().replace(/[:.]/g, "-")

// Applies the plan. Files that differ are replaced only after a yes; the old copy goes to a backup folder first.
export async function apply(
  archive: Archive,
  items: Item[],
  roots: Roots,
  prompt: Prompter,
  now = new Date(),
): Promise<Outcome[]> {
  const outcomes: Outcome[] = []
  const backupRoot = path.join(roots.state, "import-backups", stamp(now))
  for (const item of items) {
    const label = oneLine(item.path)
    const entry = archive.entries.find((candidate) => candidate.area === item.area && candidate.path === item.path)!
    if (item.state === "rejected") {
      outcomes.push({ area: item.area, path: label, action: "refused", note: item.reason })
      continue
    }
    if (item.state === "same") {
      outcomes.push({ area: item.area, path: label, action: "same" })
      continue
    }
    const root = rootOf(roots, item.area)
    const target = path.join(root, item.path)
    if (item.state === "differs") {
      const replace =
        prompt.interactive &&
        (await prompt.confirm(`Replace the current ${label} (${item.area}) with the backup? The current file is copied first. [y/N] `))
      if (!replace) {
        outcomes.push({ area: item.area, path: label, action: "kept", note: "differs; not replaced" })
        continue
      }
    }

    const local = item.state === "differs" ? await fs.readFile(target, "utf8").catch(() => undefined) : undefined
    const bytes = Buffer.from(entry.data, "base64")
    let content: Buffer = bytes

    if (item.sensitive.includes(WHOLE)) {
      const ok = await prompt.confirm(`Allow ${label}? It can start programs, loosen a protection, or could not be checked. [y/N] `)
      if (!ok) {
        outcomes.push({ area: item.area, path: label, action: item.state === "differs" ? "kept" : "skipped", note: "needs your confirmation" })
        continue
      }
    }

    const unaccepted: string[] = []
    if (entry.kind === "settings") {
      let parsed: unknown
      try {
        parsed = scrub(Bun.JSONC.parse(bytes.toString("utf8"))).value
      } catch {
        parsed = undefined
      }
      if (parsed !== undefined) {
        // Each sensitive key is asked on its own; a key the user declines keeps the local value, if there is one.
        if (isObject(parsed)) {
          for (const key of item.sensitive) {
            if (!(await prompt.confirm(`Allow key "${oneLine(key)}" in ${label}? It can start programs or loosen protections. [y/N] `))) {
              unaccepted.push(key)
              delete parsed[key]
            }
          }
        }
        let current: unknown
        try {
          current = local === undefined ? undefined : Bun.JSONC.parse(local)
        } catch {
          current = undefined
        }
        const merged = restoreSecrets(current, parsed) as Record<string, unknown>
        if (isObject(current) && isObject(merged))
          for (const key of unaccepted) if (key in current) merged[key] = current[key]
        content = Buffer.from(JSON.stringify(merged, null, 2) + "\n")
      }
    }

    if (item.state === "differs") {
      const copy = path.join(backupRoot, item.area, item.path)
      await fs.mkdir(path.dirname(copy), { recursive: true, mode: 0o700 })
      await fs.copyFile(target, copy, fs.constants.COPYFILE_EXCL)
      await fs.chmod(copy, 0o600)
      await fs.rm(target)
    }
    await fs.mkdir(path.dirname(target), { recursive: true, mode: 0o700 })
    const handle = await fs.open(target, "wx", 0o600)
    try {
      await handle.writeFile(content)
    } finally {
      await handle.close()
    }
    const note = unaccepted.length ? `skipped keys: ${unaccepted.map(oneLine).join(", ")}` : undefined
    outcomes.push({
      area: item.area,
      path: label,
      action: item.state === "differs" ? "replaced" : "created",
      note: item.state === "differs" ? `old copy in ${oneLine(backupRoot)}` : note,
    })
  }
  return outcomes
}
