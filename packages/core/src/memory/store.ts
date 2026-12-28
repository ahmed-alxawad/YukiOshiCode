// Adapted from YukiOshi Code, commit d8dbcdc2c6ed299074d1d71f8e70f91d53fe1ceb (MIT License), for OpenCode 2.6.7.
// This keeps the fork's explicit-only markdown format; it does not use Kilo Code's storage implementation.
import fs from "node:fs/promises"
import path from "node:path"
import { replaceFile } from "@yukioshi/util/atomic-replace"
import { MemoryMarkdown } from "./markdown.js"
import { MemoryPaths } from "./paths.js"
import { MemorySchema } from "./schema.js"
import { MemorySlug } from "./slug.js"

export namespace MemoryStore {
  /** Default total size for one project's entries. */
  export const DEFAULT_MAX_CHARS = 4_000
  /** Keep a saved note short enough to be useful in every prompt. */
  export const ENTRY_MAX = 500

  export type Saved = { key: string; changed: boolean; full?: { used: number; max: number } }

  /** Keep each note on one line so it cannot introduce a heading or a second entry. */
  export function tidy(text: string) {
    return text.replace(/\s*[\r\n\u2028\u2029]+\s*/g, " ").trim()
  }

  function entrySize(entry: { key: string; text: string }) {
    return entry.key.length + entry.text.length
  }

  /** Characters used by all entries in the project. */
  export async function used(root: string) {
    let total = 0
    for (const name of MemorySchema.Sources)
      for (const entry of MemoryMarkdown.parse(await readSource(root, name))) total += entrySize(entry)
    return total
  }

  export type SearchHit = { source: MemorySchema.Source; section: string; key: string; text: string; score: number }

  const queues = new Map<string, Promise<void>>()

  /** Serializes read-modify-write operations so simultaneous tool calls don't overwrite one another. */
  function queue<A>(root: string, task: () => Promise<A>): Promise<A> {
    const prior = queues.get(root) ?? Promise.resolve()
    const next = prior.then(task, task)
    const settled = next.then(
      () => undefined,
      () => undefined,
    )
    queues.set(root, settled)
    void settled.then(() => {
      if (queues.get(root) === settled) queues.delete(root)
    })
    return next
  }

  async function ensureDir(root: string) {
    await fs.mkdir(root, { recursive: true, mode: 0o700 })
  }

  async function readFileSafe(file: string) {
    try {
      return await fs.readFile(file, "utf8")
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return ""
      throw error
    }
  }

  async function writeFileAtomic(file: string, text: string) {
    const temporary = path.join(path.dirname(file), `.${path.basename(file)}.${crypto.randomUUID()}.tmp`)
    try {
      await fs.writeFile(temporary, text, { encoding: "utf8", flag: "wx", mode: 0o600 })
      await replaceFile(temporary, file)
    } catch (error) {
      await fs.rm(temporary, { force: true }).catch(() => undefined)
      throw error
    }
  }

  export async function readSource(root: string, name: MemorySchema.Source): Promise<string> {
    return readFileSafe(MemoryPaths.source(root, name))
  }

  function defaultSection(name: MemorySchema.Source) {
    if (name === "corrections.md") return "Corrections"
    if (name === "environment.md") return "Environment"
    return "Facts"
  }

  export function remember(input: {
    root: string
    file: MemorySchema.Source
    text: string
    key?: string
    maxChars?: number
  }): Promise<Saved> {
    return queue(input.root, async () => {
      await ensureDir(input.root)
      const file = MemoryPaths.source(input.root, input.file)
      const note = tidy(input.text)
      if (!note) return { key: "", changed: false }
      const key =
        tidy(input.key ?? "").replaceAll(" :: ", " : ") ||
        MemorySlug.safe(note, { max: MemorySlug.max.key, fallback: "note", lower: true })
      const current = await readFileSafe(file)
      const { text, changed } = MemoryMarkdown.upsert({
        text: current,
        section: defaultSection(input.file),
        line: MemoryMarkdown.line(key, note),
      })
      if (!changed) return { key, changed }
      const max = input.maxChars ?? DEFAULT_MAX_CHARS
      if (!Number.isSafeInteger(max) || max < 0)
        throw new RangeError("memory maxChars must be a non-negative integer")
      const before = MemoryMarkdown.parse(current).reduce((sum, entry) => sum + entrySize(entry), 0)
      const after = MemoryMarkdown.parse(text).reduce((sum, entry) => sum + entrySize(entry), 0)
      const total = (await used(input.root)) - before + after
      if (total > max && after > before) return { key, changed: false, full: { used: total - after + before, max } }
      await writeFileAtomic(file, text)
      return { key, changed }
    })
  }

  export function forget(input: { root: string; query: string }): Promise<{ removed: number; files: MemorySchema.Source[] }> {
    const needle = input.query.trim().toLowerCase()
    if (!needle) return Promise.resolve({ removed: 0, files: [] })
    return queue(input.root, async () => {
      await ensureDir(input.root)
      let removed = 0
      const touched: MemorySchema.Source[] = []
      for (const name of MemorySchema.Sources) {
        const file = MemoryPaths.source(input.root, name)
        const current = await readFileSafe(file)
        if (!current) continue
        const result = MemoryMarkdown.remove({
          text: current,
          match: (entry) =>
            entry.key.toLowerCase() === needle ||
            entry.key.toLowerCase().includes(needle) ||
            entry.text.toLowerCase().includes(needle),
        })
        if (result.count === 0) continue
        removed += result.count
        touched.push(name)
        await writeFileAtomic(file, result.text)
      }
      return { removed, files: touched }
    })
  }

  export async function search(input: { root: string; query: string; limit: number }): Promise<SearchHit[]> {
    const terms = input.query.toLowerCase().split(/\s+/).filter(Boolean)
    if (terms.length === 0) return []
    const hits: SearchHit[] = []
    for (const name of MemorySchema.Sources) {
      const text = await readSource(input.root, name)
      for (const entry of MemoryMarkdown.parse(text)) {
        const haystack = `${entry.key} ${entry.text}`.toLowerCase()
        const score = terms.reduce((sum, term) => sum + (haystack.includes(term) ? 1 : 0), 0)
        if (score > 0) hits.push({ source: name, section: entry.section, key: entry.key, text: entry.text, score })
      }
    }
    return hits.sort((a, b) => b.score - a.score).slice(0, input.limit)
  }

  export async function catalog(input: { root: string; query?: string }) {
    const filter = input.query?.trim().toLowerCase() ?? ""
    const bySource: Partial<Record<MemorySchema.Source, MemoryMarkdown.Entry[]>> = {}
    let count = 0
    for (const name of MemorySchema.Sources) {
      const text = await readSource(input.root, name)
      const entries = MemoryMarkdown.parse(text).filter(
        (entry) => !filter || `${entry.key} ${entry.text}`.toLowerCase().includes(filter),
      )
      if (entries.length === 0) continue
      bySource[name] = entries
      count += entries.length
    }
    return { bySource, count }
  }
}
