/** Agents a task can be sent to. `auto` lets the backend choose. */
export type AgentName = "auto" | "claude" | "codex" | "antigravity" | "opencode"

/** The session a task takes: fresh, the named one, or the named one forked or taken over (when it may be open elsewhere). */
export type TaskSession = "fresh" | { pick: string } | { fork: string } | { take: string }

/** An agent that has its own sessions: every agent but `auto`. */
export type NamedAgent = Exclude<AgentName, "auto">

export type AgentPrompt =
  | { kind: "task"; agent: AgentName; task: string; session?: TaskSession; isolation?: "docker" }
  | { kind: "pick"; agent: NamedAgent }
  | { kind: "plan"; task: string }
  | { kind: "usage" }
  | { kind: "jobs" }
  | { kind: "open"; target: string }
  /** A `%agent` or `%jobs` prompt in a form that does not exist. It never reaches the model; `message` says the right form. */
  | { kind: "invalid"; message: string }
  /**
   * `@name text` sent to a running job. Only when a job matches it is the text a message to that job; otherwise the
   * prompt is ordinary text for the model (see runAgentPrompt), so a file mention such as `@file.ts` is unchanged.
   */
  | { kind: "message"; target: string; text: string }

const AGENT_WORDS: Record<string, AgentName> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  antigravity: "antigravity",
  opencode: "opencode",
  auto: "auto",
}

const PREFIX_PATTERN = /^%([a-z]+)(?:\s([\s\S]*))?$/
// Spaces before an agent or `%jobs` prompt are not part of the text: they are read as if they were not typed,
// so such a prompt never reaches the model by accident of the spacing.
const LEADING_SPACES = /^ +/
/**
 * Session flags after an agent word. `--session <id>` takes the id, and may be followed by `--fork` (a new session from
 * it) or `--take` (take it over, when it may be open elsewhere). `--new` and `--pick` take none.
 */
const SESSION_ID_FLAG = /^--session\s+(\S+)(?=\s|$)(?:\s+--(fork|take)(?=\s|$))?/
const SESSION_FLAG = /^--(new|pick)(?=\s|$)/
// `--docker` runs the job in a container. Only the user types it, so it is the only way a job asks for one.
const DOCKER_FLAG = /^--docker(?=\s|$)/

// `@name` then text on the same line. Needs text after the name, so `@file.ts` alone stays a file mention.
const MENTION_PATTERN = /^@([A-Za-z0-9_.-]+)\s+([\s\S]*\S)\s*$/

/**
 * True when the text starts with a file or agent the user picked from the `@` list. That mention wins over a
 * running job of the same name: the prompt is ordinary text for the model.
 */
export function startsWithMention(text: string, mentions: readonly (string | undefined)[]) {
  return mentions.some((mention) => mention !== undefined && mention.startsWith("@") && text.startsWith(mention))
}

/**
 * Reads a prompt that starts with `%` followed by a known word, or `@name text`. Anything else,
 * including an unknown word or a bare word with extra text, returns undefined
 * and stays ordinary text.
 */
export function parseAgentPrompt(text: string): AgentPrompt | undefined {
  const mention = MENTION_PATTERN.exec(text)
  if (mention) return { kind: "message", target: mention[1]!, text: mention[2]! }
  const spaced = LEADING_SPACES.test(text)
  const match = PREFIX_PATTERN.exec(text.replace(LEADING_SPACES, ""))
  if (!match) return undefined
  const word = match[1]!
  const rest = (match[2] ?? "").trim()

  const agent = AGENT_WORDS[word]
  if (agent && agent !== "auto") return agentTask(agent, rest, word)
  if (agent) return { kind: "task", agent, task: rest }
  // Only the agent words and `%jobs` take leading spaces; the other commands stay ordinary text when spaced.
  if (spaced && word !== "jobs") return undefined
  if (word === "plan") return { kind: "plan", task: rest }
  if (word === "open" && !/\s/.test(rest)) return { kind: "open", target: rest }
  // `%jobs` with text is not a form of the command, and the text must still not reach the model.
  if (word === "jobs" && rest !== "") return { kind: "invalid", message: `"%jobs" takes no text. Send "%jobs" alone to open the jobs.` }
  if (rest !== "") return undefined
  if (word === "usage") return { kind: "usage" }
  if (word === "jobs") return { kind: "jobs" }
  return undefined
}

/**
 * A task for one agent. Without a flag it continues the folder's session. `--new` starts fresh,
 * `--session <id>` continues the named session, and `--pick` alone lists the sessions. `--docker` (first) runs the job
 * in a container.
 */
function agentTask(agent: NamedAgent, rest: string, word: string): AgentPrompt {
  const docker = DOCKER_FLAG.exec(rest)
  if (!docker) return sessionTask(agent, rest, word)
  const prompt = sessionTask(agent, rest.slice(docker[0].length).trim(), word)
  // A container is a choice for a job: a list or any other form does not take it, and the text stays for a fix.
  if (prompt.kind !== "task")
    return {
      kind: "invalid",
      message: `"%${word} --docker" starts a job in a container: send "%${word} --docker <text>", or "%${word} --docker --new <text>" for a fresh session.`,
    }
  return { ...prompt, isolation: "docker" }
}

function sessionTask(agent: NamedAgent, rest: string, word: string): AgentPrompt {
  const withId = SESSION_ID_FLAG.exec(rest)
  if (withId) {
    const task = rest.slice(withId[0].length).trim()
    const id = withId[1]!
    if (withId[2] === "fork") return { kind: "task", agent, task, session: { fork: id } }
    if (withId[2] === "take") return { kind: "task", agent, task, session: { take: id } }
    return { kind: "task", agent, task, session: { pick: id } }
  }
  const flag = SESSION_FLAG.exec(rest)
  if (!flag) return { kind: "task", agent, task: rest }
  const task = rest.slice(flag[0].length).trim()
  if (flag[1] === "new") return { kind: "task", agent, task, session: "fresh" }
  if (task === "") return { kind: "pick", agent }
  // The text after --pick would otherwise reach the model. Say the right form and keep the text in the composer.
  return {
    kind: "invalid",
    message: `"%${word} --pick" takes no text. Send "%${word} --pick" alone to list the sessions, or "%${word} --session <id> <text>" to continue one.`,
  }
}
