import { plain } from "@yukioshi/core/background-agents/format"
import type { SessionMessageInfo } from "@yukioshi/client"

/** Characters of a snippet, and how far back from the first hit it starts, so the hit sits near its middle. */
const WIDTH = 120
const BEFORE = 40

export type TranscriptHit = { messageID: string; snippet: string; created: number }

const text = (value: unknown) => (typeof value === "string" ? value : "")

/**
 * What a message can be found by: prompts, shell commands, assistant text, and each tool call's name with its
 * command, description or path. Reasoning and tool output are not searched.
 */
export function searchableText(message: SessionMessageInfo): string {
  if (message.type === "user") return message.text
  if (message.type === "shell") return message.command
  if (message.type !== "assistant") return ""
  return message.content
    .flatMap((part) => {
      if (part.type === "text") return [part.text]
      if (part.type !== "tool") return []
      const input: Record<string, unknown> =
        "input" in part.state && typeof part.state.input === "object" ? part.state.input : {}
      return [part.name, text(input.command), text(input.description), text(input.path), text(input.filePath)]
    })
    .join("\n")
}

/** Lower-case words of a query; a message matches when every word occurs in its text. */
export function queryWords(query: string) {
  return query.trim().toLowerCase().split(/\s+/).filter(Boolean)
}

/**
 * The loaded messages that match the query, newest first, each with a short snippet around its first hit (the
 * start of the text when there is no query). Only the given messages are searched; nothing is sent.
 */
export function findTranscriptHits(messages: readonly SessionMessageInfo[], query: string): TranscriptHit[] {
  const words = queryWords(query)
  const hits: TranscriptHit[] = []
  for (const message of messages) {
    const body = searchableText(message)
    if (body.trim() === "") continue
    const lower = body.toLowerCase()
    if (!words.every((word) => lower.includes(word))) continue
    const at = words.length === 0 ? 0 : Math.min(...words.map((word) => lower.indexOf(word)))
    const from = Math.max(0, at - BEFORE)
    const to = Math.min(body.length, from + WIDTH)
    const shown = body.slice(from, to).replace(/\s+/g, " ").trim()
    const snippet = plain(`${from > 0 ? "..." : ""}${shown}${to < body.length ? "..." : ""}`)
    hits.push({ messageID: message.id, snippet, created: message.time.created })
  }
  return hits.reverse()
}
