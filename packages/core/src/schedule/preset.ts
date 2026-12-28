// Schedule presets for `schedule add`: "every 30m", "daily 09:00", "weekly mon 09:00". Each preset is turned into a
// plain 5-field cron expression, so the system schedulers (cron, launchd, Windows) need no change.
// "after" and "at" need one-time runs, which the job store does not have yet, so they are refused for now.

const DAYS: Record<string, number> = { sun: 0, mon: 1, tue: 2, wed: 3, thu: 4, fri: 5, sat: 6 }

const KEYWORD = /^(every|daily|weekly|after|at)\b/i

/** Whether the text starts like a preset (a valid or invalid one). Plain cron expressions are never presets. */
export function isPreset(text: string): boolean {
  return KEYWORD.test(text.trim())
}

function clock(text: string): { hour: number; minute: number } {
  const match = /^(\d{1,2}):(\d{2})$/.exec(text)
  if (!match) throw new Error(`Invalid time "${text}": write it as HH:MM, for example 09:00`)
  const hour = Number(match[1])
  const minute = Number(match[2])
  if (hour > 23 || minute > 59) throw new Error(`Invalid time "${text}": hour must be 0-23 and minute 0-59`)
  return { hour, minute }
}

/**
 * Converts a preset to a 5-field cron expression. Returns undefined when the text is not a preset, so the caller
 * keeps treating it as cron. Throws a message that says how to write the preset when it is malformed.
 */
export function presetToCron(text: string): string | undefined {
  const trimmed = text.trim()
  if (!isPreset(trimmed)) return undefined
  const parts = trimmed.split(/\s+/)
  const keyword = parts[0].toLowerCase()

  if (keyword === "every") {
    const match = /^every\s+(\d+)\s*(m|min|minutes?|h|hours?)$/i.exec(trimmed)
    if (!match) throw new Error(`Invalid preset "${trimmed}": write "every 30m" or "every 2h"`)
    const n = Number(match[1])
    if (match[2].toLowerCase().startsWith("m")) {
      if (n < 1 || n > 59 || 60 % n !== 0)
        throw new Error(`Invalid preset "${trimmed}": minutes must divide 60 (for example every 15m, every 30m)`)
      return n === 1 ? "* * * * *" : `*/${n} * * * *`
    }
    if (n < 1 || n > 23 || 24 % n !== 0)
      throw new Error(`Invalid preset "${trimmed}": hours must divide 24 (for example every 1h, every 6h)`)
    return n === 1 ? "0 * * * *" : `0 */${n} * * *`
  }

  if (keyword === "daily") {
    if (parts.length !== 2) throw new Error(`Invalid preset "${trimmed}": write "daily 09:00"`)
    const { hour, minute } = clock(parts[1])
    return `${minute} ${hour} * * *`
  }

  if (keyword === "weekly") {
    if (parts.length !== 3) throw new Error(`Invalid preset "${trimmed}": write "weekly mon 09:00"`)
    const day = DAYS[parts[1].toLowerCase()]
    if (day === undefined) throw new Error(`Invalid day "${parts[1]}": use mon, tue, wed, thu, fri, sat or sun`)
    const { hour, minute } = clock(parts[2])
    return `${minute} ${hour} * * ${day}`
  }

  throw new Error(`The "${keyword}" preset is not available yet: use "every", "daily" or "weekly", or a 5-field cron`)
}
