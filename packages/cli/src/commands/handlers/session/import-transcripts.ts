import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { DateTime, Schema } from "effect"
import { Agent } from "@yukioshi/schema/agent"
import { Model } from "@yukioshi/schema/model"
import { Money } from "@yukioshi/schema/money"
import { Project } from "@yukioshi/schema/project"
import { Provider } from "@yukioshi/schema/provider"
import { Session } from "@yukioshi/schema/session"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { SessionTransfer } from "@yukioshi/schema/session-transfer"

export type Source = "claude" | "codex"

type Tool = { name: string; input: unknown; output?: string }
type Block = { kind: "text"; text: string } | { kind: "tool"; id: string }
type Turn = { role: "user"; text: string; time: number } | { role: "assistant"; blocks: Block[]; time: number }

export type Conversation = {
  source: Source
  title?: string
  directory?: string
  model?: string
  turns: Turn[]
  tools: Map<string, Tool>
}

const MAX_FILE_SIZE = 50 * 1024 * 1024
const MAX_LINE_LENGTH = 1_048_576
const OUTPUT_MAX = 2_000
const DETAIL_MAX = 200

const INJECTED_TAGS =
  "environment_context|user_instructions|permissions instructions|local-command-caveat|local-command-stdout|local-command-stderr|command-name|command-message|command-args|system-reminder|task-notification|user-prompt-submit-hook"
const INJECTED_START = new RegExp(`^<\\s*\\/?\\s*(?:${INJECTED_TAGS})(?:\\s+[^>]*|\\s*)>`, "i")
const INJECTED_BLOCK = new RegExp(`<(?:${INJECTED_TAGS})(?:\\s+[^>]*)?>[\\s\\S]*?<\\/(?:${INJECTED_TAGS})>`, "gi")

function clip(text: string, max: number) {
  return text.length > max ? `${text.slice(0, max)}\n… (${text.length - max} more characters)` : text
}

export function sanitizeTitle(raw: string): string {
  let title = raw
    .replace(/\x1b\[[0-9;]*[a-zA-Z]/g, "")
    .replace(/[\r\n\x00-\x1f\x7f-\x9f]/g, " ")
    .replace(/\s+/g, " ")
    .trim()
  if (title.includes("..") || path.isAbsolute(title) || /^[a-zA-Z]:[\\/]/.test(title)) {
    title = path.basename(title) || "conversation"
  }
  title = title.replace(/[/\\]/g, " ").replace(/\s+/g, " ").trim()
  return clip(title || "conversation", 100)
}

export function sanitizeToolName(name: string): string {
  const cleaned = name
    .replace(/\x1b\[[0-9;]*[a-zA-Z]/g, "")
    .replace(/[\r\n]+/g, " ")
    .replace(/[\x00-\x1f\x7f-\x9f]/g, "")
    .replace(/[*`#]/g, "")
    .replace(/\s+/g, " ")
    .trim()
  return clip(cleaned || "tool", 64)
}

function time(value: unknown, fallback: number) {
  const parsed = typeof value === "string" ? Date.parse(value) : Number.NaN
  return Number.isFinite(parsed) ? parsed : fallback
}

function words(text: string) {
  const stripped = text.replace(INJECTED_BLOCK, "").trim()
  return stripped && !INJECTED_START.test(stripped) ? stripped : undefined
}

function textOf(value: unknown): string {
  if (typeof value === "string") return value
  if (!Array.isArray(value)) return ""
  return value
    .map((item) =>
      item && typeof item === "object" && "text" in item ? String((item as { text: unknown }).text) : "",
    )
    .filter(Boolean)
    .join("\n")
}

class Builder {
  turns: Turn[] = []
  tools = new Map<string, Tool>()

  user(text: string, at: number) {
    const last = this.turns.at(-1)
    if (last?.role === "user") last.text = `${last.text}\n\n${text}`
    else this.turns.push({ role: "user", text, time: at })
  }

  private assistant(at: number) {
    const last = this.turns.at(-1)
    if (last?.role === "assistant") return last
    const turn: Turn = { role: "assistant", blocks: [], time: at }
    this.turns.push(turn)
    return turn
  }

  text(text: string, at: number) {
    if (text.trim()) this.assistant(at).blocks.push({ kind: "text", text: text.trim() })
  }

  tool(id: string, name: string, input: unknown, at: number) {
    this.tools.set(id, { name, input })
    this.assistant(at).blocks.push({ kind: "tool", id })
  }

  output(id: string, output: string) {
    const tool = this.tools.get(id)
    if (tool) tool.output = output
  }
}

function parse(content: string) {
  const values: Record<string, unknown>[] = []
  for (const line of content.split("\n")) {
    if (!line.trim() || line.length > MAX_LINE_LENGTH) continue
    try {
      const value: unknown = JSON.parse(line)
      if (value && typeof value === "object" && !Array.isArray(value)) values.push(value as Record<string, unknown>)
    } catch {
      // Live transcript files can end with a partially written record.
    }
  }
  return values
}

/** Which tool wrote the transcript, from its lines. */
export function detect(lines: Record<string, unknown>[]): Source | undefined {
  if (lines.some((line) => line.type === "session_meta" || line.type === "response_item")) return "codex"
  if (lines.some((line) => (line.type === "user" || line.type === "assistant") && line.message)) return "claude"
  return undefined
}

export function fromClaude(lines: Record<string, any>[], now = Date.now()): Conversation {
  const build = new Builder()
  let title: string | undefined
  let directory: string | undefined
  let model: string | undefined
  for (const line of lines) {
    if (typeof line.aiTitle === "string") title = line.aiTitle
    else if (line.type === "summary" && typeof line.summary === "string") title ??= line.summary
    if (line.isSidechain || line.isMeta || (line.type !== "user" && line.type !== "assistant")) continue
    directory ??= typeof line.cwd === "string" ? line.cwd : undefined
    const at = time(line.timestamp, now)
    const content = line.message?.content
    if (line.type === "assistant") {
      if (typeof line.message?.model === "string" && !line.message.model.startsWith("<")) model = line.message.model
      for (const block of Array.isArray(content) ? content : []) {
        if (block?.type === "text") build.text(String(block.text ?? ""), at)
        if (block?.type === "tool_use") build.tool(String(block.id), String(block.name), block.input, at)
      }
      continue
    }
    if (typeof content === "string") {
      const text = words(content)
      if (text) build.user(text, at)
      continue
    }
    const said: string[] = []
    for (const block of Array.isArray(content) ? content : []) {
      if (block?.type === "tool_result") build.output(String(block.tool_use_id), textOf(block.content))
      if (block?.type === "text") {
        const text = words(String(block.text ?? ""))
        if (text) said.push(text)
      }
    }
    if (said.length) build.user(said.join("\n\n"), at)
  }
  return { source: "claude", title, directory, model, turns: build.turns, tools: build.tools }
}

export function fromCodex(lines: Record<string, any>[], now = Date.now()): Conversation {
  const build = new Builder()
  let directory: string | undefined
  let model: string | undefined
  for (const line of lines) {
    const payload = line.payload ?? {}
    const at = time(line.timestamp, now)
    if (line.type === "session_meta") directory ??= typeof payload.cwd === "string" ? payload.cwd : undefined
    if (line.type === "turn_context" && typeof payload.model === "string") model = payload.model
    if (line.type !== "response_item") continue
    if (payload.type === "message" && payload.role === "user") {
      const text = words(textOf(payload.content))
      if (text) build.user(text, at)
    }
    if (payload.type === "message" && payload.role === "assistant") build.text(textOf(payload.content), at)
    if (payload.type === "function_call" || payload.type === "custom_tool_call") {
      let input: unknown = payload.arguments ?? payload.input
      if (typeof input === "string" && payload.type === "function_call") {
        try {
          input = JSON.parse(input)
        } catch {
          // Keep a provider's malformed argument string visible in the tool note.
        }
      }
      build.tool(String(payload.call_id), String(payload.name), input, at)
    }
    if (payload.type === "function_call_output" || payload.type === "custom_tool_call_output") {
      let output = typeof payload.output === "string" ? payload.output : textOf(payload.output)
      try {
        const value: unknown = JSON.parse(output)
        if (value && typeof value === "object" && "output" in value && typeof value.output === "string")
          output = value.output
      } catch {
        // Plain text tool output is already the display form.
      }
      build.output(String(payload.call_id), output)
    }
  }
  return { source: "codex", directory, model, turns: build.turns, tools: build.tools }
}

function detail(input: unknown) {
  if (typeof input === "string") return clip(input.split("\n")[0] ?? "", DETAIL_MAX)
  if (!input || typeof input !== "object") return ""
  const value = input as Record<string, unknown>
  for (const key of ["command", "cmd", "file_path", "filePath", "path", "pattern", "url", "query", "description"]) {
    const item = value[key]
    if (typeof item === "string") return clip(item, DETAIL_MAX)
    if (Array.isArray(item) && item.every((part) => typeof part === "string")) return clip(item.join(" "), DETAIL_MAX)
  }
  try {
    return clip(JSON.stringify(input), DETAIL_MAX)
  } catch {
    return ""
  }
}

function note(tool: Tool | undefined) {
  const cleanName = sanitizeToolName(tool?.name ?? "tool")
  const what = clip(detail(tool?.input).replace(/\s+/g, " ").trim(), DETAIL_MAX)
  const head = `**${cleanName}**${what ? ` \`${what.replaceAll("`", "'")}\`` : ""}`
  const output = tool?.output?.trim()
  return output ? `${head}\n\`\`\`\n${clip(output, OUTPUT_MAX).replaceAll("\`\`\`", "'''")}\n\`\`\`` : head
}

const NAMES: Record<Source, string> = { claude: "Claude Code", codex: "Codex" }

/** Convert a transcript to the 2.6.7 session import contract. */
export function toExport(
  conversation: Conversation,
  input: { providerID: string; modelID: string; directory: string },
): SessionTransfer.Data {
  const first = conversation.turns.find((turn) => turn.role === "user")
  const firstWords = first?.role === "user" ? first.text.replace(/\s+/g, " ").slice(0, 60) : "conversation"
  const sessionID = Session.ID.create()
  const created = conversation.turns[0]?.time ?? Date.now()
  const updated = conversation.turns.at(-1)?.time ?? created
  const model = { providerID: Provider.ID.make(input.providerID), id: Model.ID.make(input.modelID) }
  const messages: SessionMessage.Info[] = []
  for (const turn of conversation.turns) {
    const id = SessionMessage.ID.create()
    const at = DateTime.makeUnsafe(turn.time)
    if (turn.role === "user") {
      messages.push({ id, type: "user", text: turn.text, time: { created: at } })
      continue
    }
    const content: SessionMessage.AssistantContent[] = turn.blocks.map((block) => ({
      type: "text",
      text: block.kind === "text" ? block.text : note(conversation.tools.get(block.id)),
    }))
    if (!content.length) continue
    messages.push({
      id,
      type: "assistant",
      agent: Agent.ID.make("build"),
      model,
      content,
      finish: "stop",
      time: { created: at, completed: at },
    })
  }
  return {
    info: {
      id: sessionID,
      projectID: Project.ID.global,
      cost: Money.USD.zero,
      tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
      time: { created: DateTime.makeUnsafe(created), updated: DateTime.makeUnsafe(updated) },
      title: `${sanitizeTitle(conversation.title ?? firstWords)} (from ${NAMES[conversation.source]})`,
      model,
      location: { directory: Session.Info.fields.location.fields.directory.make(input.directory) },
    },
    messages,
  }
}

/** The request body: times go as the server's numbers, which plain JSON.stringify would turn into text. */
export function toJson(data: SessionTransfer.Data) {
  return JSON.stringify(Schema.encodeSync(SessionTransfer.Data)(data))
}

/**
 * Reads a transcript as 2.6.7 session data. Without a file, the newest transcript held for `directory`
 * is used. A transcript of the other source is refused, so that a Codex file is never imported as Claude.
 * `configured` is the `model` of the config as "provider/model"; without it the source's default provider is used.
 */
export async function importTranscript(source: Source, file: string | undefined, directory: string, configured?: string) {
  const found = file ?? (await latest(source, directory))
  if (!found) throw new Error(`No ${NAMES[source]} conversation was found for ${directory}. Pass its .jsonl file.`)
  if (file !== undefined && !(await fs.stat(file).then((stat) => stat.isFile(), () => false)))
    throw new Error(`File not found: ${file}. Check the path to the .jsonl conversation file.`)
  const conversation = await readTranscript(found).catch((error: unknown) => {
    throw new Error(`Cannot read transcript ${found}: ${error instanceof Error ? error.message : String(error)}`)
  })
  if (!conversation) throw new Error(`${found} is not a Claude Code or Codex transcript.`)
  if (conversation.source !== source)
    throw new Error(`${found} is a ${NAMES[conversation.source]} transcript, not a ${NAMES[source]} one.`)
  if (!conversation.turns.some((turn) => turn.role === "user"))
    throw new Error(`${found} has no messages from you to import, so there is nothing to continue. Pick a conversation that has at least one prompt.`)
  const [providerID, ...modelID] = configured?.split("/") ?? []
  const model =
    configured && modelID.length
      ? { providerID: providerID!, modelID: modelID.join("/") }
      : source === "claude"
        ? { providerID: "anthropic", modelID: conversation.model ?? "claude" }
        : { providerID: "openai", modelID: conversation.model ?? "gpt" }
  return { source, data: toExport(conversation, { ...model, directory }) }
}

export async function readTranscript(file: string) {
  const stat = await fs.stat(file)
  if (!stat.isFile()) throw new Error(`Transcript path is not a file: ${file}`)
  if (stat.size > MAX_FILE_SIZE) throw new Error(`Transcript file is too large: ${file} (max 50 MB)`)
  const lines = parse(await fs.readFile(file, "utf8"))
  const source = detect(lines)
  if (!source) return undefined
  return source === "claude" ? fromClaude(lines) : fromCodex(lines)
}

async function newest(files: string[]) {
  const stats = await Promise.all(
    files.map((file) =>
      fs
        .stat(file)
        .then((stat) => ({ file, mtime: stat.mtimeMs }))
        .catch(() => undefined),
    ),
  )
  return stats
    .filter((item): item is { file: string; mtime: number } => item !== undefined)
    .toSorted((a, b) => b.mtime - a.mtime)
    .map((item) => item.file)
}

async function list(dir: string, match: (name: string) => boolean, depth = 0): Promise<string[]> {
  const entries = await fs.readdir(dir, { withFileTypes: true }).catch(() => [])
  const nested = await Promise.all(
    entries.map((entry) => {
      const full = path.join(dir, entry.name)
      if (entry.isDirectory() && depth < 4) return list(full, match, depth + 1)
      return Promise.resolve(entry.isFile() && match(entry.name) ? [full] : [])
    }),
  )
  return nested.flat()
}

/** The newest Claude Code or Codex conversation held in `directory`. */
export async function latest(source: Source, directory: string, home = os.homedir()) {
  if (source === "claude") {
    const root = process.env.CLAUDE_CONFIG_DIR ?? path.join(home, ".claude")
    const folder = path.join(root, "projects", directory.replace(/[^a-zA-Z0-9]/g, "-"))
    return (await newest(await list(folder, (name) => name.endsWith(".jsonl"))))[0]
  }
  const root = path.join(process.env.CODEX_HOME ?? path.join(home, ".codex"), "sessions")
  for (const file of await newest(await list(root, (name) => name.startsWith("rollout-") && name.endsWith(".jsonl")))) {
    const handle = await fs.open(file, "r").catch(() => undefined)
    if (!handle) continue
    const head = await handle
      .read({ buffer: Buffer.alloc(64 * 1024), position: 0 })
      .then((read) => read.buffer.subarray(0, read.bytesRead).toString("utf8").split("\n")[0] ?? "")
      .finally(() => handle.close())
    try {
      const meta: unknown = JSON.parse(head)
      if (
        meta &&
        typeof meta === "object" &&
        "type" in meta &&
        meta.type === "session_meta" &&
        "payload" in meta &&
        meta.payload &&
        typeof meta.payload === "object" &&
        "cwd" in meta.payload &&
        typeof meta.payload.cwd === "string" &&
        path.resolve(meta.payload.cwd) === path.resolve(directory)
      )
        return file
    } catch {
      // Ignore malformed session headers and check the next candidate.
    }
  }
  return undefined
}
