// Plans an import of memory from another assistant's export. Nothing is written here: the caller shows the plan,
// and only the entries the user confirms are saved. The file is untrusted: it is size-limited, every note is masked
// for secrets, scanned for injected instructions, and an existing key is never overwritten.
import { MemoryScan } from "./scan.js"

export namespace MemoryImport {
  export const MAX_BYTES = 64 * 1024
  export const MAX_NOTES = 200
  const NOTE_MAX = 500

  export type Candidate = {
    key: string
    text: string
    state: "new" | "warned" | "exists" | "refused"
    reasons: string[]
  }

  export type Plan = { candidates: Candidate[]; tooLarge: boolean; truncated: boolean }

  /** Bullet lines become notes; `key :: text` keeps its key, and a bare bullet gets a numbered key. */
  export function plan(input: {
    text: string
    existingKeys: ReadonlySet<string>
    redact: (text: string) => string
  }): Plan {
    if (Buffer.byteLength(input.text, "utf8") > MAX_BYTES) return { candidates: [], tooLarge: true, truncated: false }
    const bullets = input.text
      .split(/\r?\n/)
      .map((line) => line.match(/^\s*[-*]\s+(.+)$/)?.[1])
      .filter((line): line is string => line !== undefined)
    const candidates: Candidate[] = []
    const seen = new Set<string>(input.existingKeys)
    for (const [index, bullet] of bullets.slice(0, MAX_NOTES).entries()) {
      const separated = bullet.match(/^(.+?)\s::\s(.+)$/)
      // The key is written into memory and the prompt like the text, so it is masked too.
      const key = input.redact((separated?.[1] ?? `imported-${index + 1}`).trim().slice(0, 256))
      const text = input.redact((separated?.[2] ?? bullet).replace(/\s+/g, " ").trim())
      candidates.push(classify(key, text, seen))
      seen.add(key)
    }
    return { candidates, tooLarge: false, truncated: bullets.length > MAX_NOTES }
  }

  function classify(key: string, text: string, seen: Set<string>): Candidate {
    if (!text) return { key, text, state: "refused", reasons: ["empty note"] }
    if (text.length > NOTE_MAX) return { key, text, state: "refused", reasons: [`longer than ${NOTE_MAX} characters`] }
    const scan = MemoryScan.check(`${key}\n${text}`)
    if (scan.level === "refuse") return { key, text, state: "refused", reasons: scan.reasons }
    if (seen.has(key)) return { key, text, state: "exists", reasons: ["key already in memory, not overwritten"] }
    return { key, text, state: scan.level === "warn" ? "warned" : "new", reasons: scan.reasons }
  }
}
