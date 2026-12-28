import { plain } from "@yukioshi/core/background-agents/format"
import type { SessionMessageInfo } from "@yukioshi/client"

/** Longer text is cut so the focus view stays readable; the full text is still in the transcript. */
const LIMIT = 600

export type FocusView = {
  prompt?: string
  tools: Array<{ name: string; count: number }>
  answer?: string
}

/**
 * The last turn: its prompt, the tools it ran (by name, most used first) and its final answer. Reads only the
 * transcript already loaded, so it sends nothing and costs no tokens.
 */
export function focusView(messages: readonly SessionMessageInfo[]): FocusView {
  const start = Math.max(0, messages.findLastIndex((message) => message.type === "user"))
  const turn = messages.slice(start)
  const prompt = turn[0]?.type === "user" ? turn[0].text.trim() : undefined
  const counts = new Map<string, number>()
  let answer: string | undefined
  for (const message of turn) {
    if (message.type !== "assistant") continue
    for (const part of message.content) {
      if (part.type === "tool") counts.set(part.name, (counts.get(part.name) ?? 0) + 1)
    }
    const text = message.content
      .filter((part) => part.type === "text")
      .map((part) => part.text)
      .join("\n")
      .trim()
    if (text) answer = text
  }
  const tools = [...counts]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name))
  return { prompt: prompt || undefined, tools, answer }
}

function shorten(text: string) {
  return text.length > LIMIT ? `${text.slice(0, LIMIT).trimEnd()}...` : text
}

/** The focus view as plain text for a dialog. */
export function formatFocusView(view: FocusView) {
  const tools = view.tools.length
    ? view.tools.map((tool) => `${tool.name} x${tool.count}`).join(", ")
    : "none"
  return plain([
    `Last prompt: ${view.prompt ? shorten(view.prompt) : "none yet"}`,
    `Tools: ${tools}`,
    `Final answer: ${view.answer ? shorten(view.answer) : "none yet"}`,
  ].join("\n\n"))
}
