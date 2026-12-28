import type { Millis, UsageWindow } from "@yukioshi/agents/types"
import { plain } from "@yukioshi/core/background-agents/format"

/**
 * One agent's (or one plan's) limits for the sidebar. `fetched` is the time of the value, or none when there is no
 * reading. `shared` names a limit that several entries use (the same ChatGPT plan for YukiOshi and Codex): entries
 * with the same `shared` name become one line, labelled with that name and listing the entries' names.
 */
export type UsageEntry = {
  name: string
  windows: UsageWindow[]
  fetched: Millis | null | undefined
  shared?: string
}

export type UsageLine = {
  /** The label of the line: the entry name, or the shared name with the names of its entries. */
  label: string
  /** The line as shown: "Claude 5h 62% · week 41%", with " (5 min ago)" when the value is old. */
  text: string
}

/** A value older than this is shown with its age. */
export const STALE_AFTER_MS = 2 * 60_000

const FIVE_HOUR = /\b5\s*(h|hours?)\b/i
const WEEK = /\bweek\b/i

function findWindow(windows: UsageWindow[], pattern: RegExp) {
  return windows.find((window) => window.model === null && pattern.test(window.name))
}

/** " (5 min ago)" when the value is older than two minutes; nothing when it is fresh or its time is unknown. */
export function ageSuffix(fetched: Millis | null | undefined, now: Millis) {
  if (fetched === null || fetched === undefined) return ""
  const age = now - fetched
  if (age <= STALE_AFTER_MS) return ""
  return ` (${Math.floor(age / 60_000)} min ago)`
}

/**
 * The sidebar lines of the entries. Every line shows the 5 hour and the week window: a window that is not there is
 * "unknown", never a guessed value. An entry with neither is "<name> unknown". Entries sharing a `shared` name are
 * one line, read from the newest value among them. Model windows are not in the sidebar (see the usage dialog).
 */
export function usageLines(entries: readonly UsageEntry[], now: Millis): UsageLine[] {
  const groups = new Map<string, UsageEntry[]>()
  for (const entry of entries) {
    const key = entry.shared ?? `\u0000${groups.size}`
    groups.set(key, [...(groups.get(key) ?? []), entry])
  }
  return [...groups].map(([key, members]) => {
    const shared = members[0]?.shared !== undefined
    const label = shared ? `${plain(key)} (${members.map((member) => plain(member.name)).join(", ")})` : plain(members[0]?.name ?? "")
    const newest = members.reduce<UsageEntry | undefined>((best, member) => {
      if (member.fetched === null || member.fetched === undefined) return best
      if (best?.fetched === null || best?.fetched === undefined || member.fetched > best.fetched) return member
      return best
    }, undefined)
    const windows = newest?.windows ?? members[0]?.windows ?? []
    const fetched = newest?.fetched
    const parts: string[] = []
    const five = findWindow(windows, FIVE_HOUR)
    const week = findWindow(windows, WEEK)
    if (five || week) {
      parts.push(five ? `5h ${Math.round(five.percent_left)}%` : "5h unknown")
      parts.push(week ? `week ${Math.round(week.percent_left)}%` : "week unknown")
    }
    const body = parts.length === 0 ? "unknown" : parts.join(" · ")
    return { label, text: `${label} ${body}${ageSuffix(fetched, now)}` }
  })
}
