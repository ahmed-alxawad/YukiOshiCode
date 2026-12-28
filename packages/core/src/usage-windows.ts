export * as UsageWindows from "./usage-windows.js"

/** The plans signed in directly whose usage windows YukiOshi keeps. */
export type Plan = "chatgpt" | "supergrok" | "zai-coding-plan" | "qwen-coding-plan"

export const plans: readonly Plan[] = ["chatgpt", "supergrok", "zai-coding-plan", "qwen-coding-plan"]

export interface Window {
  /** For example "5 hours" or "week". */
  name: string
  /** 0 to 100. */
  percent_left: number
  /** Epoch milliseconds, or null when the program gives no reset time. */
  resets_at: number | null
  minutes: number | null
  /** Set when the window counts for one model only. */
  model: string | null
}

/**
 * Where one window sits in a response's headers. Header names are lowercase. A window is read only when its percent
 * header is present; the reset and minutes headers are optional.
 */
export interface Spec {
  name: string
  percent_left: string
  resets_at?: string
  minutes?: string
  model?: string
}

/**
 * Header names per plan. None is verified yet: the repo and the study clones hold no 5 hour or week header for these
 * plans, and no account was read to find one. Empty tables mean every window reads "unknown". Fill a table only from a
 * captured response of a real sign-in, and cite that capture next to the entry.
 */
export const specs: Record<Plan, readonly Spec[]> = {
  chatgpt: [],
  supergrok: [],
  "zai-coding-plan": [],
  "qwen-coding-plan": [],
}

export interface Read {
  /** Windows the response gave, with reset times still ahead. Empty means unknown. */
  windows: Window[]
  /** The response had a value this module could not read. Null when the read is clean. */
  error: string | null
  /** A window's reset time had passed when read: its value is no longer current and a new read is due. */
  reset_passed: boolean
}

const percentPattern = /^\d{1,3}(\.\d+)?$/
const integerPattern = /^\d+$/

/** Epoch seconds, epoch milliseconds, or an ISO date. Anything else is undefined. */
export function parseReset(value: string): number | undefined {
  if (integerPattern.test(value)) {
    const number = Number(value)
    return number < 1e12 ? number * 1000 : number
  }
  const date = Date.parse(value)
  return Number.isNaN(date) ? undefined : date
}

/** Reads the windows of one response. Missing headers are unknown; malformed ones are an error, never a guess. */
export function parse(headers: Readonly<Record<string, string>>, now: number, table: readonly Spec[]): Read {
  const values = new Map<string, string>()
  for (const [name, value] of Object.entries(headers)) values.set(name.toLowerCase(), value.trim())

  const windows: Window[] = []
  let error: string | null = null
  let resetPassed = false
  for (const spec of table) {
    const percent = values.get(spec.percent_left)
    if (percent === undefined) continue
    if (!percentPattern.test(percent) || Number(percent) > 100) {
      error = `malformed ${spec.percent_left}`
      continue
    }

    const reset = spec.resets_at === undefined ? undefined : values.get(spec.resets_at)
    let resetsAt: number | null = null
    if (reset !== undefined) {
      const parsed = parseReset(reset)
      if (parsed === undefined) {
        error = `malformed ${spec.resets_at}`
        continue
      }
      resetsAt = parsed
    }

    const minutesText = spec.minutes === undefined ? undefined : values.get(spec.minutes)
    let minutes: number | null = null
    if (minutesText !== undefined) {
      if (!integerPattern.test(minutesText)) {
        error = `malformed ${spec.minutes}`
        continue
      }
      minutes = Number(minutesText)
    }

    if (resetsAt !== null && resetsAt <= now) {
      resetPassed = true
      continue
    }
    windows.push({
      name: spec.name,
      percent_left: Number(percent),
      resets_at: resetsAt,
      minutes,
      model: spec.model === undefined ? null : (values.get(spec.model) ?? null),
    })
  }
  return { windows, error, reset_passed: resetPassed }
}

interface Entry {
  fetched: number
  windows: Window[]
  error: string | null
}

/** One report, as the usage watcher shows it. `age_ms` is measured from `fetched`, the time of the kept value. */
export interface Snapshot {
  plan: Plan
  windows: Window[]
  fetched: number
  age_ms: number
  error: string | null
  /**
   * ChatGPT sign-in and Codex may be the same subscription. Merging needs the account identity, which is not read, so
   * `certain` stays false and a display must not merge them.
   */
  same_plan: { agent: "codex"; certain: false } | null
}

/** Last values per plan, kept with their time. Failed reads keep the older windows and set `error`. */
export class Store {
  readonly #entries = new Map<Plan, Entry>()

  /** Reads one response's headers for `plan` and keeps the result. Returns what the read found. */
  record(plan: Plan, headers: Readonly<Record<string, string>>, now: number, table?: readonly Spec[]): Read {
    const read = parse(headers, now, table ?? specs[plan])
    const previous = this.#entries.get(plan)
    if (read.error === null) {
      this.#entries.set(plan, { fetched: now, windows: read.windows, error: null })
    } else {
      this.#entries.set(plan, {
        fetched: previous?.fetched ?? now,
        windows: previous?.windows ?? [],
        error: read.error,
      })
    }
    return read
  }

  /** Records that the last read of `plan` failed without any response headers, such as a network error. */
  fail(plan: Plan, error: string, now: number) {
    const previous = this.#entries.get(plan)
    this.#entries.set(plan, { fetched: previous?.fetched ?? now, windows: previous?.windows ?? [], error })
  }

  /** The kept values as of `now`. Windows whose reset time has passed are dropped, so they read unknown. */
  snapshot(now: number): Snapshot[] {
    return plans.flatMap((plan) => {
      const entry = this.#entries.get(plan)
      if (entry === undefined) return []
      return [
        {
          plan,
          windows: entry.windows.filter((window) => window.resets_at === null || window.resets_at > now),
          fetched: entry.fetched,
          age_ms: Math.max(0, now - entry.fetched),
          error: entry.error,
          same_plan: plan === "chatgpt" ? { agent: "codex" as const, certain: false as const } : null,
        },
      ]
    })
  }
}
