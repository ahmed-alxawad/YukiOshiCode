// Mirrors crates/protocol/src/data.rs. The JSON keys are the Rust field names (snake_case),
// enum values are the snake_case variant names, and `Option<T>` is `T | null` because serde
// always writes it. Input-only types mark `#[serde(default)]` fields as optional.

/** Milliseconds since 1970. */
export type Millis = number
export type JobId = string

export type AgentKind = "claude" | "codex" | "antigravity" | "opencode"
export type AgentChoice = "auto" | AgentKind

export interface AgentInfo {
  kind: AgentKind
  /** The program the user installed. Null when there is none. */
  program: string | null
  version: string | null
  models: ModelInfo[]
  abilities: Abilities
  /** Why the agent cannot be used right now, in words for the user. */
  problem: string | null
}

export interface ModelInfo {
  id: string
  name: string | null
  size: ModelSize
  efforts: string[]
}

export type ModelSize = "small" | "medium" | "large"

export interface Abilities {
  /** Takes a message while a turn is running. */
  steer: boolean
  resume: boolean
  output_schema: boolean
  permission_requests: boolean
  usage: boolean
}

/** What a job may do. Input only: every field may be left out. */
export interface Policy {
  access?: Access
  network?: boolean
  /** Checked in order, the first match decides. Without a match the job waits for an answer. */
  rules?: PolicyRule[]
}

export type Access = "read_only" | "project" | "full"

export interface PolicyRule {
  action: Action
  /** `*` stands for any text, everything else is literal. */
  pattern: string
  effect: Effect
}

export type Action = "command" | "edit" | "read" | "network" | "tool"
export type Effect = "allow" | "deny" | "ask"

/** Parameters of `job.start`. Input only. */
export interface JobSpec {
  /** Chosen by the client. A second start with the same id returns the first job. */
  client_id?: string | null
  agent?: AgentChoice
  prompt: string
  cwd: string
  /** Give the job a git worktree of its own. */
  worktree?: boolean
  model?: string | null
  effort?: string | null
  policy?: Policy
  /** JSON schema for the final answer. */
  output_schema?: unknown
  limits?: Limits
  parent?: JobId | null
  /** The agent's own session id, to continue a session that exists already. */
  resume?: string | null
  title?: string | null
}

/** Input only. */
export interface Limits {
  minutes?: number | null
  turns?: number | null
  cost_usd?: number | null
}

export type JobState =
  | "queued"
  | "starting"
  | "working"
  | "waiting"
  | "idle"
  | "held"
  | "done"
  | "failed"
  | "stopped"

export interface JobInfo {
  id: JobId
  client_id: string | null
  title: string | null
  agent: AgentKind
  model: string | null
  state: JobState
  cwd: string
  worktree: string | null
  parent: JobId | null
  native_session_id: string | null
  created: Millis
  updated: Millis
  last_seq: number
  requests: Request[]
  tokens: Tokens
  turns: number
  restarts: number
  /** When a held job goes on. */
  held_until: Millis | null
  error: string | null
}

export interface JobResult {
  job: JobId
  state: JobState
  text: string | null
  structured: unknown
  files: FileChange[]
  tokens: Tokens
  error: string | null
}

export interface Tokens {
  input: number
  output: number
  cache_read: number
  cache_write: number
  cost_usd: number | null
}

/** One event. `parent_tool` is left out by serde when there is none. */
export type Event = {
  /** Counts up over all jobs, so that a client can go on where it stopped. */
  seq: number
  job: JobId
  time: Millis
  /** Set when the event comes from a subagent of the agent: the id of the tool call behind it. */
  parent_tool?: string
} & EventBody

export type EventBody =
  | { type: "state"; state: JobState }
  | { type: "started"; native_session_id: string | null; model: string | null }
  /** A piece of a message that is still being written. */
  | { type: "text"; delta: string }
  /** A complete message. */
  | { type: "message"; text: string }
  | { type: "thinking"; delta: string }
  | ({ type: "tool" } & ToolCall)
  | ({ type: "file_change" } & FileChange)
  | ({ type: "request" } & Request)
  | { type: "request_closed"; id: string; answer: Answer | null }
  | ({ type: "tokens" } & Tokens)
  | ({ type: "turn_end" } & TurnEnd)
  | ({ type: "usage" } & UsageReport)
  | { type: "notice"; level: Level; text: string }
  | { type: "exit"; code: number | null; reason: string | null }

export interface ToolCall {
  id: string
  name: string
  title: string | null
  status: ToolStatus
  input: unknown
  output: string | null
}

export type ToolStatus = "running" | "done" | "failed" | "denied"

export interface FileChange {
  path: string
  kind: ChangeKind
}

export type ChangeKind = "added" | "changed" | "deleted"

/** Something the agent wants to know before it goes on. */
export interface Request {
  id: string
  kind: RequestKind
  title: string
  detail: string | null
  /** For permissions: what the policy rules are matched against. */
  action: Action | null
  target: string | null
  options: RequestOption[]
}

export type RequestKind = "permission" | "question"

export interface RequestOption {
  id: string
  label: string
}

export interface Answer {
  decision: Decision
  /** Input may leave it out; the backend then uses `once`. */
  scope?: Scope
  /** The id of the chosen option, for questions. */
  option?: string | null
  text?: string | null
}

export type Decision = "allow" | "deny" | "reply"
export type Scope = "once" | "session"

export interface TurnEnd {
  outcome: Outcome
  structured: unknown
  error: string | null
  /** For `limit`: when the quota is back. */
  resets_at: Millis | null
}

export type Outcome = "done" | "failed" | "interrupted" | "limit"
export type Level = "info" | "warning" | "error"

export type SendMode = "steer" | "queue"

export interface UsageReport {
  agent: AgentKind
  windows: UsageWindow[]
  fetched: Millis
  /** Where the numbers come from, for the user. */
  source: string
  note: string | null
}

export interface UsageWindow {
  /** For example "5 hours" or "week". */
  name: string
  percent_left: number
  resets_at: Millis | null
  minutes: number | null
  /** Set when the window counts for one model only. */
  model: string | null
}

/** Parameters of `plan.preview`. Input only. */
export interface PlanRequest {
  agent?: AgentChoice
  model?: string | null
  prompt?: string | null
  output_schema?: boolean
  /** Percent of each quota that automatic choices leave untouched, by agent. */
  reserve?: Partial<Record<AgentKind, number>>
}

export interface Plan {
  agent: AgentKind
  model: string | null
  effort: string | null
  /** One sentence for the user. */
  reason: string
  others: PlanAlternative[]
}

export interface PlanAlternative {
  agent: AgentKind
  percent_left: number | null
  why_not: string
}
