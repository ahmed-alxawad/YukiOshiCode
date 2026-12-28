export type AgentWord = {
  word: string
  description: string
}

/** Every word after `%`, in the order the completion list shows them. */
export const AGENT_WORDS: readonly AgentWord[] = [
  { word: "claude", description: "Send a task to Claude Code. --new starts fresh, --pick lists its sessions, --docker runs it in the container" },
  { word: "codex", description: "Send a task to Codex. --new starts fresh, --pick lists its sessions, --docker runs it in the container" },
  { word: "agy", description: "Send a task to Antigravity. --new starts fresh, --pick lists its sessions, --docker runs it in the container" },
  { word: "opencode", description: "Send a task to OpenCode. --new starts fresh, --pick lists its sessions, --docker runs it in the container" },
  { word: "auto", description: "Send a task and let YukiOshi choose the agent" },
  { word: "plan", description: "Show which agent and model would be picked, and why" },
  { word: "usage", description: "Show how much quota is left for each agent" },
  { word: "jobs", description: "List jobs and act on them" },
  { word: "open", description: "Open a job or agent in its own terminal" },
]

/** The text typed after a leading `%`, or undefined when the prompt is not a `%` word. */
export function agentQuery(value: string): string | undefined {
  const match = /^%([a-z]*)$/.exec(value)
  return match?.[1]
}

/**
 * The completion list opens while the typed text is the start of a known word. A
 * complete word closes it, so Enter sends the command rather than adding a space.
 */
export function agentCompletionOpen(value: string): boolean {
  const query = agentQuery(value)
  if (query === undefined) return false
  return AGENT_WORDS.some((item) => item.word.startsWith(query) && item.word !== query)
}

export type AgentOption = {
  display: string
  description: string
}

export function agentOptions(): AgentOption[] {
  return AGENT_WORDS.map((item) => ({ display: "%" + item.word, description: item.description }))
}

/** The words that start with the text typed after `%`, in list order. */
export function agentChoices(query: string): AgentOption[] {
  return agentOptions().filter((option) => option.display.slice(1).startsWith(query))
}
