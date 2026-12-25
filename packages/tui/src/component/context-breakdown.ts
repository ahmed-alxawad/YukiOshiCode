import type { AssistantMessage, Message, Part, ToolPart } from "@yukioshi/sdk/v2"
import { Token } from "@yukioshi/core/util/token"

export type ContextMessage = { info: Message; parts: Part[] }

export type ContextBreakdown = {
  used: number
  limit?: number
  system: number
  conversation: number
  files: number
  tools: number
  advice: string[]
}

// Tools whose output is the content of project files. Their output is shown as "files".
const FILE_TOOLS = new Set(["read"])

/**
 * Splits the context into kinds. The total is the real token count of the last answer. The kinds
 * are estimated from the text; "system" is what the estimate does not explain (instructions and
 * tool definitions), so the four parts add up to the total.
 */
export function contextBreakdown(messages: ContextMessage[], limit?: number): ContextBreakdown {
  const used = usedTokens(messages)
  const estimated = estimateKinds(messages)
  const explained = estimated.conversation + estimated.files + estimated.tools
  const system = Math.max(0, used - explained)
  const breakdown = { used, limit, system, ...estimated }
  return { ...breakdown, advice: advice(breakdown) }
}

function usedTokens(messages: ContextMessage[]) {
  const last = messages.findLast(
    (item): item is ContextMessage & { info: AssistantMessage } =>
      item.info.role === "assistant" && item.info.tokens.output > 0,
  )
  if (!last) return 0
  const tokens = last.info.tokens
  return tokens.input + tokens.output + tokens.reasoning + tokens.cache.read + tokens.cache.write
}

function estimateKinds(messages: ContextMessage[]) {
  const kinds = { conversation: 0, files: 0, tools: 0 }
  for (const message of messages) {
    for (const part of message.parts) {
      if (part.type === "text") kinds.conversation += Token.estimate(part.text)
      if (part.type !== "tool") continue
      if (FILE_TOOLS.has(part.tool)) kinds.files += toolTokens(part)
      else kinds.tools += toolTokens(part)
    }
  }
  return kinds
}

function toolTokens(part: ToolPart) {
  const state = part.state
  const input = Token.estimate(JSON.stringify(state.input))
  if (state.status === "completed") return input + Token.estimate(state.output)
  if (state.status === "error") return input + Token.estimate(state.error)
  return input
}

function advice(b: Omit<ContextBreakdown, "advice">): string[] {
  if (b.used === 0) return ["Nothing is in the context yet."]
  const lines: string[] = []
  const share = (tokens: number) => tokens / b.used
  if (b.limit && b.used / b.limit >= 0.8) {
    lines.push("Close to the limit. Start a new session with /new to keep room for the next task.")
  }
  if (share(b.files) >= 0.3) {
    lines.push("Files you read fill much of it. Ask for the lines you need instead of whole files.")
  }
  if (share(b.conversation) >= 0.5) {
    lines.push("The conversation is long. Start a new session with /new and paste a short summary of what still matters.")
  }
  if (share(b.tools) >= 0.25) {
    lines.push("Tool output fills much of it. Ask for shorter output, such as a narrower search.")
  }
  if (b.limit && b.system / b.limit >= 0.25) {
    lines.push("Instructions and tool definitions take much of the window. Turn off MCP servers or tools you do not use.")
  }
  return lines.length ? lines : ["Plenty of room. Nothing to trim."]
}
