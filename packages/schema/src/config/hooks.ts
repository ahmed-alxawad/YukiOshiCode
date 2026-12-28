export * as ConfigHooks from "./hooks.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

const Matcher = optional(Schema.String).annotate({
  description: "Regex matched against the whole tool id. Omit, or use '*', to match every tool.",
})
const TimeoutMs = optional(Schema.Finite).annotate({ description: "Command default 60000, HTTP default 5000." })
const FailClosed = optional(Schema.Boolean).annotate({
  description:
    "preToolUse and userPromptSubmit only: block the call or refuse the message when this hook cannot run, times out or fails, instead of warning and continuing. Default false.",
})

export const Command = Schema.Struct({
  command: Schema.String.annotate({
    description: "Shell command line. Runs with the configured `shell`; without one, with $SHELL or bash on macOS/Linux and PowerShell on Windows.",
  }),
  matcher: Matcher,
  timeoutMs: TimeoutMs,
  failClosed: FailClosed,
}).annotate({ identifier: "ConfigHookCommand" })
export type Command = Schema.Schema.Type<typeof Command>

export const Http = Schema.Struct({
  type: Schema.Literal("http").annotate({ description: "An HTTP hook: POSTs the hook's JSON to `url`." }),
  // A built-in check, not a refinement: the client generator cannot carry a custom function.
  url: Schema.String.check(
    Schema.isPattern(/^[Hh][Tt][Tt][Pp][Ss]?:\/\/(?:[^\s\/?#@]*@)?(?:\[[0-9A-Fa-f:.]+\]|[^\s\/?#@:\[\]<>\\^|]+)(?::\d{0,5})?(?:[\/?#].*)?$/),
  ).annotate({ description: "HTTP hook endpoint. Must use http:// or https://." }),
  headers: optional(Schema.Record(Schema.String, Schema.String)).annotate({
    description: "Headers to send. $NAME or ${NAME} is replaced only for variables listed in allowedEnvVars.",
  }),
  allowedEnvVars: optional(Schema.Array(Schema.String)).annotate({
    description: "Environment variables that headers may use as $NAME or ${NAME}. Others become empty.",
  }),
  allowPrivateAddress: optional(Schema.Boolean).annotate({
    description: "Allow a private, loopback or link-local destination. Honoured only for hooks in your global config.",
  }),
  matcher: Matcher,
  timeoutMs: TimeoutMs,
  failClosed: FailClosed,
}).annotate({ identifier: "ConfigHookHttp" })
export type Http = Schema.Schema.Type<typeof Http>

// An entry with `type: "http"` is an HTTP hook, never a command hook.
export const Hook = Schema.Union([Http, Command])
export type Hook = Schema.Schema.Type<typeof Hook>

const Event = (description: string) =>
  optional(Schema.Array(Hook)).annotate({
    description,
  })

export class Info extends Schema.Class<Info>("ConfigHooks.Info")({
  preToolUse: Event(
    'Before a tool call, before the permission check. Exit code 2 (or {"decision":"block"}) blocks it.',
  ),
  postToolUse: Event("After a tool call ran. The call already happened; a block is sent to the model as feedback."),
  userPromptSubmit: Event("Before your message is sent. Stdout is added to the conversation as context."),
  sessionStart: Event("When a session starts working. Stdout is added to the conversation as context."),
  stop: Event("When the session goes idle after finishing its work. A block continues the session with the reason."),
  subagentStart: Event("When a subagent session starts."),
  subagentStop: Event("When a subagent session finishes its task."),
  preCompact: Event("Before a long conversation is compacted."),
  notification: Event("When the agent is waiting for your permission approval."),
}) {}

// An agent's own hooks (its file's `hooks` key): they run in that agent's sessions only, after the global ones.
// Only the events an agent's own turns reach are accepted here.
// A struct, not a class: agent definitions are copied, and the agent list must still encode a plain copy.
export const AgentInfo = Schema.Struct({
  preToolUse: Event("Before a tool call of this agent. Exit code 2 (or {\"decision\":\"block\"}) blocks it."),
  postToolUse: Event("After a tool call of this agent ran. A block is sent to the model as feedback."),
  stop: Event("When this agent's session goes idle. A block continues the session with the reason."),
}).annotate({ identifier: "ConfigHooks.AgentInfo" })
export type AgentInfo = Schema.Schema.Type<typeof AgentInfo>
