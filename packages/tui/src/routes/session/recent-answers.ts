export type RecentAnswer = { messageID: string; text: string }

type MessageRef = { id: string; role: string }
type PartRef = { type: string; text?: string }

// Newest first. Answers without any text (tool-only turns) are skipped, so the
// numbers the user sees always point at something they can copy.
export function recentAnswers(
  messages: readonly MessageRef[],
  partsByMessage: Record<string, readonly PartRef[] | undefined>,
  limit: number,
): RecentAnswer[] {
  const answers: RecentAnswer[] = []
  for (let index = messages.length - 1; index >= 0 && answers.length < limit; index--) {
    const message = messages[index]
    if (message.role !== "assistant") continue
    const text = (partsByMessage[message.id] ?? [])
      .filter((part) => part.type === "text" && part.text !== undefined)
      .map((part) => part.text)
      .join("\n")
      .trim()
    if (!text) continue
    answers.push({ messageID: message.id, text })
  }
  return answers
}
