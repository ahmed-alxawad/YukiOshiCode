// Timeline of learned skills (the ones the agent saved for itself), from the index the curator keeps. Reading only.
// Memories are not part of this view.
export type LearnedEntry = { readonly created: number; readonly updated: number; readonly uses: number; readonly lastUsed?: number }

type Event = { readonly at: number; readonly text: string }

const day = (at: number) => new Date(at).toISOString().slice(0, 10)

export function journeyLines(index: Readonly<Record<string, LearnedEntry>>, retired: readonly string[]): string[] {
  const events: Event[] = []
  for (const [name, entry] of Object.entries(index)) {
    events.push({ at: entry.created, text: `learned  ${name}` })
    if (entry.updated !== entry.created) events.push({ at: entry.updated, text: `updated  ${name}` })
    if (entry.lastUsed !== undefined) events.push({ at: entry.lastUsed, text: `last used  ${name} (${entry.uses} use(s) in all)` })
  }
  const lines = events
    .filter((event) => Number.isFinite(event.at))
    .sort((a, b) => a.at - b.at || a.text.localeCompare(b.text))
    .map((event) => `${day(event.at)}  ${event.text}`)
  if (!lines.length) lines.push("No learned skills yet.")
  if (retired.length) lines.push(`Retired (kept in .archive, not deleted): ${[...new Set(retired)].sort().join(", ")}`)
  lines.push(`${Object.keys(index).length} learned skill(s) active.`)
  return lines
}

// Archive entries are named `<skill>-<timestamp>`; the skill name is what comes before the last dash.
export function retiredNames(entries: readonly string[]): string[] {
  return entries.map((entry) => entry.replace(/-\d+$/, ""))
}
