/** Agents a task can be sent to. `auto` lets the backend choose. */
export type AgentName = "auto" | "claude" | "codex" | "antigravity" | "opencode"

export type AgentPrompt =
  | { kind: "task"; agent: AgentName; task: string }
  | { kind: "plan"; task: string }
  | { kind: "usage" }
  | { kind: "jobs" }
  | { kind: "open"; target: string }

const AGENT_WORDS: Record<string, AgentName> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  opencode: "opencode",
  auto: "auto",
}

const PREFIX_PATTERN = /^%([a-z]+)(?:\s([\s\S]*))?$/

/**
 * Reads a prompt that starts with `%` followed by a known word. Anything else,
 * including an unknown word or a bare word with extra text, returns undefined
 * and stays ordinary text.
 */
export function parseAgentPrompt(text: string): AgentPrompt | undefined {
  const match = PREFIX_PATTERN.exec(text)
  if (!match) return undefined
  const word = match[1]!
  const rest = (match[2] ?? "").trim()

  const agent = AGENT_WORDS[word]
  if (agent) return { kind: "task", agent, task: rest }
  if (word === "plan") return { kind: "plan", task: rest }
  if (word === "open" && !/\s/.test(rest)) return { kind: "open", target: rest }
  if (rest !== "") return undefined
  if (word === "usage") return { kind: "usage" }
  if (word === "jobs") return { kind: "jobs" }
  return undefined
}
