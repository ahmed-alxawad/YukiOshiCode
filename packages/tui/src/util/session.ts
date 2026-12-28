import type { JobInfo, ModelInfo, SessionMessageInfo } from "@yukioshi/client"
import { lastAssistantWithUsage } from "@yukioshi/client/solid"
import { SessionTurn } from "@yukioshi/util/session-turn"
import { Locale } from "./locale"

type SessionNode = {
  id: string
  parentID?: string | null
}

export function sessionFamily<T extends SessionNode>(sessions: readonly T[], sessionID: string) {
  const byID = new Map(sessions.map((session) => [session.id, session]))
  const current = byID.get(sessionID)
  if (!current) return []

  const children = new Map<string, T[]>()
  sessions.forEach((session) => {
    if (!session.parentID) return
    const group = children.get(session.parentID)
    if (group) group.push(session)
    else children.set(session.parentID, [session])
  })

  function root(session: T): T {
    const parent = session.parentID ? byID.get(session.parentID) : undefined
    return parent ? root(parent) : session
  }

  function walk(parentID: string, ancestors: boolean[]): Array<{ session: T; prefix: string }> {
    const group = children.get(parentID) ?? []
    return group.flatMap((session, index) => {
      const last = index === group.length - 1
      const prefix =
        ancestors.length === 0
          ? ""
          : ancestors
              .slice(1)
              .map((ancestor) => (ancestor ? "   " : "│  "))
              .join("") + (last ? "└─ " : "├─ ")
      return [{ session, prefix }, ...walk(session.id, [...ancestors, last])]
    })
  }

  return walk(root(current).id, [])
}

export function contextUsage(
  messages: ReadonlyArray<SessionMessageInfo>,
  models: ReadonlyArray<ModelInfo> | undefined,
  boundary?: string,
) {
  const last = lastAssistantWithUsage(messages, boundary)
  if (!last) return
  const tokens =
    last.tokens.input + last.tokens.output + last.tokens.reasoning + last.tokens.cache.read + last.tokens.cache.write
  if (tokens <= 0) return
  const model = models?.find((model) => model.providerID === last.model.providerID && model.id === last.model.id)
  const promptTokens =
    Math.max(0, last.tokens.input) + Math.max(0, last.tokens.cache.read) + Math.max(0, last.tokens.cache.write)
  const hasCacheSupport =
    last.tokens.cache.read > 0 ||
    last.tokens.cache.write > 0 ||
    messages.some(
      (message) =>
        message.type === "assistant" && ((message.tokens?.cache.read ?? 0) > 0 || (message.tokens?.cache.write ?? 0) > 0),
    ) ||
    Boolean(model?.cost?.some((tier) => tier.cache.read > 0 || tier.cache.write > 0))
  const cacheHitPercent = hasCacheSupport ? SessionTurn.cacheHitPercent(last.tokens) : undefined
  return {
    tokens,
    percent: model?.limit.context ? Math.round((tokens / model.limit.context) * 100) : undefined,
    limit: model?.limit.context || undefined,
    promptTokens,
    cacheRead: Math.max(0, last.tokens.cache.read),
    cacheHitPercent,
    coldStart: hasCacheSupport && promptTokens > 0 && last.tokens.cache.read <= 0,
  }
}

export function formatContextUsage(tokens: number, percent?: number) {
  const value = Locale.number(tokens)
  return percent === undefined ? value : `${value} (${percent}%)`
}

// The `/context` text: what the client already holds, no request. The hint near the limit says what happens
// there, and only names compaction as a thing that can happen, since it can be switched off.
export function contextSummary(usage: { tokens: number; percent?: number; limit?: number } | undefined) {
  if (!usage) return "No context used yet. It fills up as you send messages."
  const of = usage.limit === undefined ? "" : ` of ${Locale.number(usage.limit)}`
  const percent = usage.percent === undefined ? "" : ` (${usage.percent}%)`
  const near = usage.percent !== undefined && usage.percent >= 80
  const hint = near
    ? " Near the limit: automatic compaction shortens older messages if it is on. /compact shortens them now."
    : ""
  return `Context: ${Locale.number(usage.tokens)} tokens${of}${percent}.${hint}`
}

// Rough split of the session's text by kind, in estimated tokens (four characters each). Only what the client
// holds: no tokenizer and no request, so the numbers are a guide, not the model's count.
export function contextParts(messages: ReadonlyArray<SessionMessageInfo>) {
  const estimate = (text: string) => Math.ceil(text.length / 4)
  const parts = { yours: 0, replies: 0, tools: 0 }
  for (const message of messages) {
    if (message.type === "user" || message.type === "synthetic" || message.type === "system") {
      parts.yours += estimate(message.text)
    } else if (message.type === "assistant") {
      for (const part of message.content) {
        if (part.type === "tool") parts.tools += estimate(JSON.stringify(part.state))
        else parts.replies += estimate(part.text)
      }
    }
  }
  return parts
}

// Plain advice under the `/context` text: when /compact or a new session helps, and what takes the room.
export function contextAdvice(
  usage: { percent?: number } | undefined,
  parts: { yours: number; replies: number; tools: number },
) {
  const total = parts.yours + parts.replies + parts.tools
  if (!usage || total === 0) return []
  const share = (value: number) => Math.round((value / total) * 100)
  const lines = [
    `Rough guess of what fills it: your messages ${share(parts.yours)}%, model replies ${share(parts.replies)}%, tool calls and their results ${share(parts.tools)}%.`,
  ]
  if (usage.percent !== undefined && usage.percent >= 50) {
    lines.push(
      "Over half full. /compact now shortens older messages and keeps the thread. /new starts a clean session if the next task is unrelated.",
    )
  }
  if (share(parts.tools) >= 60) {
    lines.push("Most of it is tool output. Ask for less output (a line range, a narrower search) to leave more room.")
  }
  return lines
}

// Running jobs in a session's tree. A subagent job belongs to the child it runs.
export function ownedJobs(jobs: readonly JobInfo[], sessionID: string, parentID: (id: string) => string | undefined) {
  return jobs.filter((job) => {
    const seen = new Set<string>()
    let current: string | undefined = job.kind === "subagent" ? job.childSessionID : job.sessionID
    while (current && !seen.has(current)) {
      if (current === sessionID) return true
      seen.add(current)
      // A subagent job runs in the direct child of the session that started it.
      current =
        parentID(current) ?? (job.kind === "subagent" && current === job.childSessionID ? job.sessionID : undefined)
    }
    return false
  })
}

// A script moved to the background ends its execute call with the job's id; its first line of code names it.
export function scriptLabel(messages: readonly SessionMessageInfo[], job: JobInfo) {
  const code = messages
    .flatMap((message) => (message.type === "assistant" ? message.content : []))
    .flatMap((part) =>
      part.type === "tool" &&
      part.name === "execute" &&
      part.state.status === "completed" &&
      part.state.metadata?.jobID === job.id &&
      typeof part.state.input.code === "string"
        ? [part.state.input.code]
        : [],
    )
    .at(-1)
  const line = code
    ?.split("\n")
    .map((item) => item.trim())
    .find((item) => item.length > 0)
  return line ?? job.title ?? "Script"
}

type ListedJob = Extract<JobInfo, { kind: "codemode" | "image" | "video" }>

// Subagents and shells have their own tabs.
export function listedJobs(jobs: readonly JobInfo[], sessionID: string) {
  return jobs.filter(
    (job): job is ListedJob =>
      job.sessionID === sessionID && (job.kind === "codemode" || job.kind === "image" || job.kind === "video"),
  )
}

// What a listed job's row says: what it is, what it runs or the file it makes, and the model when the job names one.
export function jobLabel(messages: readonly SessionMessageInfo[], job: ListedJob) {
  if (job.kind === "codemode") return { kind: "Script", title: scriptLabel(messages, job) }
  // The path may come from another machine, so either separator ends the directory.
  const title = job.path.split(/[\\/]/).at(-1) || job.path
  if (job.kind === "image") return { kind: "Image", title, detail: job.model }
  return { kind: "Video", title }
}

// A job's progress as its row shows it: the share done when the job reports one, else the step it names.
export function jobProgress(progress: JobInfo["progress"]) {
  if (progress?.progress === undefined) return progress?.message ?? progress?.phase
  const share = progress.total ? progress.progress / progress.total : progress.progress
  return `${Math.round(Math.min(1, Math.max(0, share)) * 100)}%`
}

// Same wording as the subagent tool row: the provider's name for the model, else its reference, plus the variant.
export function subagentRowModel(
  model: { providerID: string; id: string; variant?: string } | undefined,
  models: readonly Pick<ModelInfo, "providerID" | "id" | "name">[] | undefined,
) {
  if (!model) return
  const name = models?.find((item) => item.providerID === model.providerID && item.id === model.id)?.name
  return `${name ?? `${model.providerID}/${model.id}`}${model.variant ? ` (${model.variant})` : ""}`
}

// Running time of a subagent, counted from its session's creation; the same format as the jobs list.
export function subagentElapsed(created: number, now: number) {
  const ms = Math.max(0, now - created)
  return ms < 60_000 ? `${Math.floor(ms / 1000)}s` : Locale.duration(ms)
}

/** The path-scoped rule files given to the model in this session, read from the loaded transcript. */
export function loadedRules(messages: readonly { type: string; metadata?: unknown }[]) {
  const paths = messages.flatMap((message) => {
    if (message.type !== "synthetic") return []
    const instruction = (message.metadata as { instruction?: { paths?: unknown } } | undefined)?.instruction
    return Array.isArray(instruction?.paths)
      ? instruction.paths.filter((path): path is string => typeof path === "string" && /[\\/]rules[\\/][^\\/]+\.md$/.test(path))
      : []
  })
  return [...new Set(paths)]
}
