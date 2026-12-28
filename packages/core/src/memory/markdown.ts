// Adapted from YukiOshi Code, commit d8dbcdc2c6ed299074d1d71f8e70f91d53fe1ceb (MIT License), for OpenCode 2.6.7.
// Its item format follows Kilo Code's packages/kilo-memory (MIT License).
export namespace MemoryMarkdown {
  export type Entry = { section: string; key: string; text: string }

  const defaultSection = "Facts"

  export function header(section: string) {
    return `## ${section}`
  }

  export function line(key: string, text: string) {
    return `- ${key} :: ${text}`
  }

  /** Parses ordered entries; prose and malformed item lines are left out. */
  export function parse(text: string): Entry[] {
    const entries: Entry[] = []
    let section = defaultSection
    for (const raw of text.split("\n")) {
      const value = raw.trim()
      if (value.startsWith("## ")) {
        section = value.slice(3).trim() || section
        continue
      }
      if (!value.startsWith("- ") || !value.includes(" :: ")) continue
      const idx = value.indexOf(" :: ")
      const key = value.slice(2, idx).trim()
      const body = value.slice(idx + 4).trim()
      if (!key || !body) continue
      entries.push({ section, key, text: body })
    }
    return entries
  }

  /** Replaces an entry with the same key in its section, or appends a new entry. */
  export function upsert(input: { text: string; section: string; line: string }) {
    const marker = header(input.section)
    const lines = input.text.split("\n")
    const at = lines.findIndex((item) => item.trim() === marker)
    if (at === -1) {
      const next = `${input.text.trimEnd()}\n\n${marker}\n${input.line}\n`
      return { text: next, changed: next !== input.text }
    }
    const end = lines.findIndex((item, idx) => idx > at && item.trim().startsWith("## "))
    const stop = end === -1 ? lines.length : end
    const prefix = input.line.split(" :: ")[0]
    const without = lines.filter((item, idx) => idx <= at || idx >= stop || !item.trim().startsWith(`${prefix} ::`))
    const head = without.slice(0, at + 1)
    const tail = without.slice(at + 1)
    const next = [...head, input.line, ...tail].join("\n")
    return { text: next, changed: next !== input.text }
  }

  /** Removes matching entries while preserving headings and prose. */
  export function remove(input: { text: string; match: (entry: Entry) => boolean }) {
    const lines = input.text.split("\n")
    let section = defaultSection
    const kept = lines.filter((item) => {
      const value = item.trim()
      if (value.startsWith("## ")) {
        section = value.slice(3).trim() || section
        return true
      }
      if (!value.startsWith("- ") || !value.includes(" :: ")) return true
      const idx = value.indexOf(" :: ")
      const key = value.slice(2, idx).trim()
      const text = value.slice(idx + 4).trim()
      return !input.match({ section, key, text })
    })
    return { text: kept.join("\n"), count: lines.length - kept.length }
  }
}
