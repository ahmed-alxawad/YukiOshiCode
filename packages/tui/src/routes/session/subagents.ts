type SessionLink = { id: string; parentID?: string }
type StatusLike = { type: string } | undefined

// Subagents, and the subagents they start, that are still busy. The session
// itself is never included, and a cycle of parent links cannot loop forever.
export function runningSubagentIDs(
  sessions: readonly SessionLink[],
  statuses: Record<string, StatusLike>,
  sessionID: string,
): string[] {
  const seen = new Set([sessionID])
  const found: string[] = []
  let parents = [sessionID]

  while (parents.length > 0) {
    const children = sessions.filter((item) => item.parentID !== undefined && parents.includes(item.parentID))
    parents = []
    for (const child of children) {
      if (seen.has(child.id)) continue
      seen.add(child.id)
      parents.push(child.id)
      const type = statuses[child.id]?.type
      if (type === "busy" || type === "retry") found.push(child.id)
    }
  }

  return found
}
