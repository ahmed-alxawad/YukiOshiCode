// Where secrets are masked inside a session: what a tool returns (before it is stored), what is sent to the model
// (one pass over the finished request), and the way back when the model edits a file it only saw masked. Files on
// disk and the user's own stored prompts stay as they are.
export * as RedactSession from "./redact-session.js"

import { Message } from "@yukioshi/ai/effect"
import { define } from "@yukioshi/plugin/effect/plugin"
import type { Entry } from "@yukioshi/schema/config"
import { Effect } from "effect"
import { Config } from "./config.js"
import { Redact } from "./redact.js"
import { normalizeContent } from "./tool/runtime.js"

type Options = Parameters<typeof Redact.mask>[1]

const PLACEHOLDER = /\[REDACTED:[a-z0-9-]+\]/g

/** The `redact` settings in force here. An untrusted project's settings were already cut down to tightening ones. */
export function settings(entries: readonly Entry[]): Options {
  return entries.reduce<Options>(
    (merged, entry) =>
      entry.type === "document" && entry.info.redact !== undefined ? { ...merged, ...entry.info.redact } : merged,
    undefined,
  )
}

// Only text is touched: the data of images and files must arrive unchanged.
const maskContent = <T>(content: T, options: Options): T => {
  if (!Array.isArray(content)) return content
  return content.map((item) =>
    item?.type === "text" && typeof item.text === "string" ? { ...item, text: Redact.maskDeep(item.text, options) } : item,
  ) as T
}

const maskValue = (value: unknown, options: Options): unknown => {
  if (Array.isArray(value) && value.every((item) => item?.type === "text" || item?.type === "file"))
    return maskContent(value, options)
  if (value === null || typeof value !== "object" || !("content" in value)) return Redact.maskDeep(value, options)
  const { content, ...rest } = value
  return { ...Redact.maskDeep(rest, options), content: maskContent(content, options) }
}

/**
 * The request messages with secrets masked: what the user wrote, and tool calls and results (which may have been
 * stored before masking, or come from the user's own shell commands).
 */
export function maskMessages<M extends Message>(messages: ReadonlyArray<M>, options: Options): Array<M | Message> {
  if (options?.enabled === false) return [...messages]
  return messages.map((message) => {
    if (message.role === "system") return message
    let changed = false
    const content = message.content.map((part) => {
      const next =
        part.type === "text" && message.role === "user"
          ? { ...part, text: Redact.maskDeep(part.text, options) }
          : part.type === "tool-call"
            ? { ...part, input: Redact.maskDeep(part.input, options) }
            : part.type === "tool-result"
              ? { ...part, result: { ...part.result, value: maskValue(part.result.value, options) } }
              : part
      if (next === part || JSON.stringify(next) === JSON.stringify(part)) return part
      changed = true
      return next as typeof part
    })
    return changed ? Message.make({ ...message, content }) : message
  })
}

/** Masks what a tool call gives back, in place. `output` stays: code that called the tool works with the real value. */
export function maskResult(result: { content?: unknown; output?: unknown; metadata?: unknown }, options: Options) {
  if (options?.enabled === false) return
  const content = normalizeContent(result.content as Parameters<typeof normalizeContent>[0], result.output)
  const masked = maskContent(content, options)
  if (JSON.stringify(masked) !== JSON.stringify(content)) result.content = masked
  if (result.metadata !== undefined) result.metadata = Redact.maskDeep(result.metadata, options)
}

/**
 * The strings of an edit with the placeholders the model saw replaced by the secrets in the file. Throws when a
 * placeholder cannot be traced back, so that it never overwrites a secret. `write` passes an empty `oldString`.
 */
export function restoreEdit(source: string, oldString: string, newString: string, options: Options) {
  const resolved = Redact.resolveEdit(source, oldString, newString, options)
  const left = [...`${resolved.oldString}\n${resolved.newString}`.matchAll(PLACEHOLDER)]
    .map((match) => match[0])
    .find((placeholder) => !source.includes(placeholder))
  // A file without secrets may well be given the placeholder as ordinary text.
  if (left !== undefined && Redact.maskDeep(source, options) !== source)
    throw new Error(
      `${left} is a masked secret that cannot be matched to one in this file, so the change was refused. Edit text without the placeholder, or change that secret by hand.`,
    )
  return resolved
}

export const Plugin = define({
  id: "yukioshi.redact-tool-output",
  effect: Effect.fn("RedactSession.Plugin")(function* (ctx) {
    const config = yield* Config.Service
    yield* ctx.tool.hook("execute.after", (event) =>
      Effect.gen(function* () {
        if (event.status !== "completed") return
        maskResult(event.result, settings(yield* config.entries()))
      }),
    )
  }),
})
