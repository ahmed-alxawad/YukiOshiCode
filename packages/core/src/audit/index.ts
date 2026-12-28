// Local audit log ("audit": { "enabled": true } in the global config): one JSON line for each finished tool call
// and for each permission prompt and its answer, appended to <state>/audit/<date>.jsonl. Nothing leaves the machine.
// Only the global config can turn it on, so a project cannot switch it off, and secrets are masked before writing.
export * as Audit from "./index.js"

import fs from "node:fs/promises"
import path from "node:path"
import { Effect } from "effect"
import { define } from "@yukioshi/plugin/effect/plugin"
import type { Entry } from "@yukioshi/schema/config"
import { Permission } from "@yukioshi/schema/permission"
import { SessionEvent } from "@yukioshi/schema/session-event"
import { Global } from "@yukioshi/util/global"
import { Bus } from "../bus.js"
import { Config } from "../config.js"
import { Redact } from "../redact.js"

const TEXT_MAX = 500

export function root(state: string) {
  return path.join(state, "audit")
}

/** The day's log file, named after the local date. */
export function file(time: Date, dir: string) {
  const day = [time.getFullYear(), time.getMonth() + 1, time.getDate()].map((n) => String(n).padStart(2, "0")).join("-")
  return path.join(dir, `${day}.jsonl`)
}

function short(text: string) {
  const masked = Redact.scrubKnown(Redact.mask(text))
  return masked.length > TEXT_MAX ? `${masked.slice(0, TEXT_MAX)}…` : masked
}

/** The part of a tool's input worth recording: its command, file, URL, or pattern, masked and shortened. */
export function summarize(input: Record<string, unknown> | undefined) {
  const value = input ?? {}
  for (const key of ["command", "filePath", "filepath", "path", "url", "pattern", "query", "description"]) {
    if (typeof value[key] === "string") return short(value[key] as string)
  }
  return short(JSON.stringify(value))
}

/** Masks and shortens every string in a value; keys, numbers and other values are kept. */
export function sanitizeField(value: unknown): unknown {
  if (typeof value === "string") return short(value)
  if (Array.isArray(value)) return value.map(sanitizeField)
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, sanitizeField(item)]))
  }
  return value
}

const warned = new Set<string>()

/** Tightens the mode of an audit file. A refusal (some file systems) is said once per path and loses no entry. */
export async function restrict(target: string, mode: number, warn: (message: string) => void = console.warn) {
  await fs.chmod(target, mode).catch((error: unknown) => {
    if (warned.has(target)) return
    warned.add(target)
    warn(
      `audit: could not set mode ${mode.toString(8)} on ${target}: ${error instanceof Error ? error.message : String(error)}`,
    )
  })
}

/** Appends one entry to the day's file. The folder is 0700 and the file 0600, also when they already existed. */
export async function writeEntry(dir: string, entry: Record<string, unknown>, now = new Date()) {
  const target = file(now, dir)
  await fs.mkdir(path.dirname(target), { recursive: true, mode: 0o700 })
  await restrict(path.dirname(target), 0o700)
  await fs.appendFile(target, JSON.stringify({ time: now.toISOString(), ...(sanitizeField(entry) as Record<string, unknown>) }) + "\n", {
    mode: 0o600,
  })
  await restrict(target, 0o600)
}

/** Reads `audit.enabled` from the user's global config only; a project config can neither switch it on nor off. */
export function enabled(entries: readonly Entry[], globalConfigDirectory: string): boolean {
  const root = path.resolve(globalConfigDirectory)
  return entries.reduce<boolean>((on, entry) => {
    if (entry.type !== "document" || entry.path === undefined) return on
    if (path.resolve(path.dirname(entry.path)) !== root) return on
    return entry.info.audit?.enabled ?? on
  }, false)
}

// The fields of the session tool events that the audit reads.
type ToolRef = { sessionID: string; id: string }

type Pending = { readonly name: string; readonly input?: Record<string, unknown> }

export const Plugin = define({
  id: "yukioshi.audit",
  effect: Effect.fn("Audit.Plugin")(function* (ctx) {
    const config = yield* Config.Service
    const bus = yield* Bus.Service
    const global = yield* Global.Service
    const directory = ctx.location.directory
    // Tool calls are keyed by session and call id; the name arrives with the input, the input with the call.
    const pending = new Map<string, Pending>()
    const key = (sessionID: string, id: string) => `${sessionID}\u0000${id}`
    const remember = (k: string, value: Pending) => {
      if (pending.size >= 1000) pending.delete(pending.keys().next().value as string)
      pending.set(k, value)
    }

    const write = (entry: Record<string, unknown>) =>
      Effect.gen(function* () {
        if (!enabled(yield* config.entries(), global.config)) return
        yield* Effect.promise(() => writeEntry(root(global.state), { directory, ...entry })).pipe(
          Effect.catchCause((cause) => Effect.logWarning("audit log write failed", { cause })),
        )
      })

    const unsubscribe = yield* bus.listen((event) => {
      if (event.location?.directory !== directory) return Effect.void
      if (event.type === SessionEvent.Tool.Input.Started.type) {
        const data = event.data as ToolRef & { name: string }
        remember(key(data.sessionID, data.id), { name: data.name })
        return Effect.void
      }
      if (event.type === SessionEvent.Tool.Called.type) {
        const data = event.data as ToolRef & { input: Record<string, unknown> }
        const k = key(data.sessionID, data.id)
        const known = pending.get(k)
        remember(k, { name: known?.name ?? "unknown", input: data.input })
        return Effect.void
      }
      if (event.type === SessionEvent.Tool.Success.type || event.type === SessionEvent.Tool.Failed.type) {
        const data = event.data as ToolRef & { error?: { message: string } }
        const k = key(data.sessionID, data.id)
        const known = pending.get(k)
        pending.delete(k)
        const failed = event.type === SessionEvent.Tool.Failed.type
        return write({
          event: "tool",
          session: data.sessionID,
          tool: known?.name ?? "unknown",
          status: failed ? "error" : "completed",
          input: summarize(known?.input),
          ...(failed ? { error: short(String(data.error?.message ?? "")) } : {}),
        })
      }
      if (event.type === Permission.Event.Asked.type) {
        const data = event.data as Permission.Request
        return write({
          event: "permission.asked",
          session: data.sessionID,
          permission: data.action,
          patterns: data.resources.slice(0, 8).map(short),
        })
      }
      if (event.type === Permission.Event.Replied.type) {
        const data = event.data as { sessionID: string; reply: string }
        return write({ event: "permission.replied", session: data.sessionID, reply: data.reply })
      }
      return Effect.void
    })
    yield* Effect.addFinalizer(() => unsubscribe)
  }),
})
