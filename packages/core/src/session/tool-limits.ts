import type { Tool } from "../tool.js"
import type { SessionMessage } from "./message.js"

/** The nudge starts on the third identical call in a turn. */
export const REPEAT_NUDGE_AT = 3
const STRONG_NUDGE_AT = 5
const MARKER = "\n\n[Repeated call] "

/**
 * Tools left out of a catch-all timeout: shell owns its timeout, while subagent and question
 * may wait on another session or a person. Naming one explicitly still applies a timeout.
 */
const TIMEOUT_EXEMPT = new Set(["shell", "subagent", "question"])

export interface Limits {
  readonly repeat_nudge?: boolean
  readonly timeout?: number | Readonly<Record<string, number>>
}

/** JSON with sorted keys, so `{a, b}` and `{b, a}` compare equal. */
function stable(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`
  if (value && typeof value === "object")
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${stable((value as Record<string, unknown>)[key])}`)
      .join(",")}}`
  return JSON.stringify(value) ?? "null"
}

/** The tool's result text without a nudge added earlier. */
export function stripNudge(output: string) {
  const index = output.indexOf(MARKER)
  return index === -1 ? output : output.slice(0, index)
}

/** Remove notes previously added by {@link withNudge}, preserving file content. */
function stripContentNudge(content: ReadonlyArray<Tool.Content>): ReadonlyArray<Tool.Content> {
  return content.flatMap((part): Tool.Content[] => {
    if (part.type !== "text") return [part]
    const text = stripNudge(part.text)
    if (text === "" && part.text !== "") return []
    return [{ ...part, text }]
  })
}

/** How many earlier calls in the current turn had this tool, input, and result. */
export function priorRepeats(
  messages: readonly SessionMessage.Info[],
  tool: string,
  input: unknown,
  content: ReadonlyArray<Tool.Content>,
) {
  const lastUser = messages.findLastIndex((message) => message.type === "user")
  const key = stable(input)
  const result = stable(stripContentNudge(content))
  let count = 0
  for (const message of messages.slice(lastUser + 1)) {
    if (message.type !== "assistant") continue
    for (const part of message.content) {
      if (part.type !== "tool" || part.name !== tool || part.state.status !== "completed") continue
      if (stable(part.state.input) === key && stable(stripContentNudge(part.state.content)) === result) count++
    }
  }
  return count
}

/** The note added to a repeated call's result, or an empty string when it is not repeated often enough. */
export function nudge(tool: string, calls: number) {
  if (calls < REPEAT_NUDGE_AT) return ""
  const tens = calls % 100
  const suffix = tens >= 11 && tens <= 13 ? "th" : ({ 1: "st", 2: "nd", 3: "rd" } as Record<number, string>)[calls % 10]
  const ordinal = `${calls}${suffix ?? "th"}`
  return calls < STRONG_NUDGE_AT
    ? `${MARKER}This is the ${ordinal} time this turn that ${tool} ran with the same input and returned the same result. Use the result you already have instead of calling it again. If you are stuck, try a different approach or say what is blocking you.`
    : `${MARKER}Stop repeating this call: ${tool} has now run ${calls} times this turn with the same input and the same result, and calling it again will not change that. Change your approach, or stop and explain what you need.`
}

/** Append a repeat note as tool content while leaving the original result intact. */
export function withNudge(content: ReadonlyArray<Tool.Content>, tool: string, calls: number): ReadonlyArray<Tool.Content> {
  const note = nudge(tool, calls)
  return note ? [...content, { type: "text", text: note }] : content
}

/** The time limit for a tool in milliseconds, or undefined for none. A limit of 0 turns it off. */
export function timeoutFor(limits: Limits | undefined, tool: string) {
  const timeout = limits?.timeout
  if (timeout === undefined) return undefined
  if (typeof timeout === "number") return timeout > 0 && !TIMEOUT_EXEMPT.has(tool) ? timeout : undefined
  const own = timeout[tool]
  if (own !== undefined) return own > 0 ? own : undefined
  const all = timeout["*"]
  return all !== undefined && all > 0 && !TIMEOUT_EXEMPT.has(tool) ? all : undefined
}

export function timeoutMessage(tool: string, ms: number) {
  const seconds = ms >= 1000 ? `${Math.round(ms / 100) / 10} s` : `${ms} ms`
  return `The ${tool} tool did not finish within ${seconds} and was stopped. Try a smaller request or a different approach.`
}

export * as ToolLimits from "./tool-limits.js"
