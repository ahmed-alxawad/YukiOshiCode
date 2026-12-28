import { randomUUID } from "node:crypto"
import fs from "node:fs/promises"
import path from "node:path"
import { AIError } from "@yukioshi/ai/effect"
import { replaceFile } from "@yukioshi/util/atomic-replace"
import { Global } from "@yukioshi/util/global"
import type { ConfigFallback } from "@yukioshi/schema/config/fallback"
import type { Entry } from "@yukioshi/schema/config"

export const DEFAULT_COOLDOWN_S = 300

type RestEntry = { readonly until: number; readonly to: string }
type Resting = Record<string, RestEntry>

const restFile = (state: string) => path.join(state, "fallback-rest.json")
const writeQueue = new Map<string, Promise<void>>()

/** True when trying a different model could plausibly finish the step. */
export function eligible(error: unknown): error is AIError {
  if (!(error instanceof AIError)) return false

  switch (error.reason._tag) {
    // Another model may use a different credential or billing pool.
    case "Authentication":
    case "QuotaExceeded":
    case "RateLimit":
      return true
    // These failures are about the request or its content, not this model's availability.
    case "ContextOverflow":
    case "ContentFilter":
      return false
    default:
      return error.isRetryable
  }
}

/** Configured provider/model references still to try, in order. */
export function candidates(models: readonly string[] | undefined, tried: ReadonlySet<string>) {
  return (models ?? [])
    .map((item) => item.trim())
    .filter((item) => item.includes("/") && !tried.has(item))
}

export type OnInvalid = (message: string) => void

// A broken file must not stop a turn: it counts as empty and is reported, and the next write replaces it.
async function readRest(state: string, invalid: OnInvalid): Promise<Resting> {
  const file = restFile(state)
  const broken = (why: string): Resting => {
    invalid(`Ignoring fallback cooldown state at ${file}: ${why}`)
    return {}
  }
  let value: unknown
  try {
    value = JSON.parse(await fs.readFile(file, "utf8"))
  } catch (cause) {
    if ((cause as NodeJS.ErrnoException).code === "ENOENT") return {}
    return broken(cause instanceof SyntaxError ? "it is not valid JSON" : "it cannot be read")
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return broken("it is not a JSON object")

  const resting: Resting = {}
  for (const [model, entry] of Object.entries(value)) {
    const item = entry as Partial<RestEntry> | null
    if (!item || !Number.isFinite(item.until) || typeof item.to !== "string" || item.to.length === 0)
      return broken(`the entry for ${model} is invalid`)
    resting[model] = { until: item.until as number, to: item.to }
  }
  return resting
}

/** The `fallback` settings of all config documents, later ones over earlier ones. Undefined unless switched on. */
export function configured(entries: readonly Entry[]) {
  const merged = entries.reduce<ConfigFallback.Info>(
    (result, entry) => (entry.type === "document" ? { ...result, ...entry.info.fallback } : result),
    {},
  )
  return merged.enabled === true ? merged : undefined
}

function serialize<T>(state: string, operation: () => Promise<T>): Promise<T> {
  const previous = writeQueue.get(state) ?? Promise.resolve()
  const current = previous.then(operation, operation)
  const tail = current.then(
    () => undefined,
    () => undefined,
  )
  writeQueue.set(state, tail)
  return current.finally(() => {
    if (writeQueue.get(state) === tail) writeQueue.delete(state)
  })
}

async function writeRest(state: string, resting: Resting) {
  const file = restFile(state)
  const temporary = `${file}.${process.pid}.${randomUUID()}.tmp`
  await fs.mkdir(state, { recursive: true })
  try {
    await fs.writeFile(temporary, JSON.stringify(resting), { encoding: "utf8", flag: "wx", mode: 0o600 })
    await replaceFile(temporary, file)
  } finally {
    await fs.rm(temporary, { force: true })
  }
}

/** Records that `model` failed over to `to`; it rests for `seconds`. */
export async function rest(
  model: string,
  to: string,
  seconds: number,
  now = Date.now(),
  state = Global.Path.state,
  invalid: OnInvalid = () => {},
) {
  if (seconds <= 0) return
  if (!Number.isFinite(seconds) || !Number.isFinite(now)) throw new RangeError("Fallback cooldown values must be finite")
  if (!model.trim() || !to.trim()) throw new Error("Fallback cooldown requires source and target model references")

  await serialize(state, async () => {
    const resting = Object.fromEntries(Object.entries(await readRest(state, invalid)).filter(([, entry]) => entry.until > now))
    resting[model] = { until: now + seconds * 1000, to }
    await writeRest(state, resting)
  })
}

/** Resolve the active replacement for a model that is resting, following short cooldown chains. */
export async function restingTarget(
  model: string,
  now = Date.now(),
  state = Global.Path.state,
  invalid: OnInvalid = () => {},
) {
  if (!Number.isFinite(now)) throw new RangeError("Fallback cooldown time must be finite")
  const resting = await readRest(state, invalid)
  let current = model
  const seen = new Set([model])
  for (let hop = 0; hop < 4; hop++) {
    const entry = resting[current]
    if (!entry || entry.until <= now || seen.has(entry.to)) break
    current = entry.to
    seen.add(current)
  }
  return current === model ? undefined : current
}

export * as SessionFallback from "./fallback.js"
