import { Effect, Schema } from "effect"

// One schema per request. Unknown keys are refused, so a caller cannot slip in a policy, a
// working folder or a limit of its own: the program computes those.

const Agent = Schema.Literals(["auto", "claude", "codex", "antigravity", "opencode"])
const Job = Schema.String.check(Schema.isMinLength(1))
const Text = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(50_000))
const Title = Schema.String.check(Schema.isMaxLength(200))

const StartFields = {
  prompt: Text,
  agent: Schema.optional(Agent),
  title: Schema.optional(Title),
  model: Schema.optional(Schema.String),
  effort: Schema.optional(Schema.String),
  worktree: Schema.optional(Schema.Boolean),
  network: Schema.optional(Schema.Literals(["off", "service", "full"])),
}

export const StartRequest = Schema.Struct(StartFields)
export type StartRequest = Schema.Schema.Type<typeof StartRequest>

export const Request = Schema.Union([
  Schema.Struct({ action: Schema.Literal("list"), all: Schema.optional(Schema.Boolean) }),
  Schema.Struct({ action: Schema.Literal("start"), ...StartFields }),
  Schema.Struct({
    action: Schema.Literal("send"),
    job: Job,
    text: Text,
    mode: Schema.optional(Schema.Literals(["steer", "queue"])),
  }),
  Schema.Struct({
    action: Schema.Literal("answer"),
    job: Job,
    request: Job,
    decision: Schema.Literals(["allow", "deny", "reply"]),
    scope: Schema.optional(Schema.Literals(["once", "session"])),
    option: Schema.optional(Schema.String),
    text: Schema.optional(Schema.String),
  }),
  Schema.Struct({ action: Schema.Literal("stop"), job: Job }),
  Schema.Struct({ action: Schema.Literal("resume"), job: Job, text: Schema.optional(Text) }),
  // Without a job, the jobs of this project.
  Schema.Struct({ action: Schema.Literal("status"), job: Schema.optional(Job) }),
  Schema.Struct({ action: Schema.Literal("result"), job: Job }),
  Schema.Struct({ action: Schema.Literal("rename"), job: Job, title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(200)) }),
  Schema.Struct({
    action: Schema.Literal("wait"),
    jobs: Schema.Array(Job).check(Schema.isMinLength(1)),
    seconds: Schema.optional(Schema.Number.check(Schema.isBetween({ minimum: 0, maximum: 600 }))),
  }),
  Schema.Struct({ action: Schema.Literal("usage"), agent: Schema.optional(Agent), fresh: Schema.optional(Schema.Boolean) }),
  Schema.Struct({
    action: Schema.Literal("plan"),
    agent: Schema.optional(Agent),
    model: Schema.optional(Schema.String),
    prompt: Schema.optional(Schema.String),
  }),
  Schema.Struct({
    action: Schema.Literal("events"),
    jobs: Schema.optional(Schema.Array(Job)),
    after: Schema.optional(Schema.Number),
  }),
])
export type Request = Schema.Schema.Type<typeof Request>

/** `agy` is the short name of Antigravity; the rest of the code knows the agent as `antigravity`. */
function withAgentName(input: unknown): unknown {
  if (typeof input !== "object" || input === null || (input as { agent?: unknown }).agent !== "agy") return input
  return { ...input, agent: "antigravity" }
}

/** The request with its action, checked. A bad request is an error with the reason in words. */
export function parseRequest(input: unknown): Effect.Effect<Request, Error> {
  return Schema.decodeUnknownEffect(Request)(withoutUndefined(withAgentName(input)), { onExcessProperty: "error" }).pipe(
    Effect.mapError((error) => new Error(`Invalid request: ${String(error)}`)),
  )
}

// Optional fields that were not given arrive as undefined from the command line and the tool.
function withoutUndefined(input: unknown): unknown {
  if (typeof input !== "object" || input === null) return input
  return Object.fromEntries(Object.entries(input).filter(([, value]) => value !== undefined))
}
