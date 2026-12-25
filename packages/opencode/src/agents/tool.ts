import { Effect, Schema } from "effect"
import type { Policy } from "@yukioshi/agents"
import { Agent } from "@/agent/agent"
import { Config } from "@/config/config"
import { EffectBridge } from "@/effect/bridge"
import { InstanceState } from "@/effect/instance-state"
import { EventV2Bridge } from "@/event-v2-bridge"
import { Permission } from "@/permission"
import { Session } from "@/session/session"
import { TuiEvent } from "@/server/tui-event"
import * as Tool from "@/tool/tool"
import * as Truncate from "@/tool/truncate"
import { openClient } from "./client"
import { followInBackground, type Notice } from "./notify"
import { policyFor } from "./policy"
import { run as dispatch } from "./run"
import { parseRequest, type Request } from "./request"
import { parseSettings } from "./settings"
import DESCRIPTION from "./tool.txt"

export const Parameters = Schema.Struct({
  action: Schema.Literals(["start", "send", "wait", "read", "stop"]).annotate({
    description:
      "start: begin a job and get its id at once. send: give a running job a message. wait: return when a job needs an answer or has ended, or after seconds. read: state and result of a job. stop: end a job.",
  }),
  prompt: Schema.optional(Schema.String).annotate({
    description: "The task for start, or the message for send.",
  }),
  agent: Schema.optional(Schema.Literals(["auto", "claude", "codex", "antigravity", "opencode"])).annotate({
    description: "The agent for start. auto (default) picks one that has quota left.",
  }),
  job: Schema.optional(Schema.String).annotate({ description: "The job id, for send, read and stop." }),
  jobs: Schema.optional(Schema.Array(Schema.String)).annotate({ description: "The job ids, for wait." }),
  mode: Schema.optional(Schema.Literals(["steer", "queue"])).annotate({
    description: "For send: steer the running turn (default) or queue the message for after it.",
  }),
  title: Schema.optional(Schema.String).annotate({ description: "A short title for start." }),
  worktree: Schema.optional(Schema.Boolean).annotate({
    description: "For start: give the job a git worktree of its own, so it does not touch the working folder.",
  }),
  seconds: Schema.optional(Schema.Number).annotate({
    description: "For wait: how long to wait, at most 300. Default 60.",
  }),
})
export type Parameters = Schema.Schema.Type<typeof Parameters>

const MAX_WAIT_SECONDS = 300
const DEFAULT_WAIT_SECONDS = 60
const PREVIEW = 300

function required(value: string | undefined, name: string): Effect.Effect<string, Error> {
  if (value && value.trim() !== "") return Effect.succeed(value)
  return Effect.fail(new Error(`The agents tool needs ${name} for this action.`))
}

/** The request the action stands for. The model cannot give answers, policies or folders. */
function requestOf(params: Parameters): Effect.Effect<Request, Error> {
  switch (params.action) {
    case "start":
      return required(params.prompt, "prompt").pipe(
        Effect.flatMap((prompt) =>
          parseRequest({ action: "start", prompt, agent: params.agent, title: params.title, worktree: params.worktree }),
        ),
      )
    case "send":
      return Effect.all([required(params.job, "job"), required(params.prompt, "prompt")]).pipe(
        Effect.flatMap(([job, text]) => parseRequest({ action: "send", job, text, mode: params.mode })),
      )
    case "wait":
      return parseRequest({
        action: "wait",
        jobs: params.jobs ?? [],
        seconds: Math.min(params.seconds ?? DEFAULT_WAIT_SECONDS, MAX_WAIT_SECONDS),
      })
    case "read":
      return required(params.job, "job").pipe(Effect.flatMap((job) => parseRequest({ action: "status", job })))
    case "stop":
      return required(params.job, "job").pipe(Effect.flatMap((job) => parseRequest({ action: "stop", job })))
  }
}

/** Starting and messaging need the user's permission. Reading and waiting change nothing. */
function askFor(params: Parameters): { readonly pattern: string; readonly target: string } | undefined {
  if (params.action === "start") return { pattern: "start", target: params.agent ?? "auto" }
  if (params.action === "send") return { pattern: "send", target: params.job ?? "" }
  return undefined
}

export const AgentsTool = Tool.define(
  "agents",
  Effect.gen(function* () {
    const config = yield* Config.Service
    const agent = yield* Agent.Service
    const session = yield* Session.Service
    const permission = yield* Permission.Service
    const truncate = yield* Truncate.Service
    const events = yield* EventV2Bridge.Service
    const bridge = yield* EffectBridge.make()

    const toast = (notice: Notice) =>
      events
        .publish(TuiEvent.ToastShow, { title: notice.title, message: notice.message, variant: notice.variant, duration: 10_000 })
        .pipe(Effect.ignore)

    // The rules a job gets are the rules of the agent and of the session, as the session's own asks use them.
    const policyOf = (ctx: Tool.Context): Effect.Effect<Policy, Error> =>
      Effect.gen(function* () {
        const info = yield* agent.get(ctx.agent)
        const current = yield* session.get(ctx.sessionID).pipe(
          Effect.mapError(() => new Error("The session of this agents call is gone.")),
        )
        const rules = Permission.merge(info.permission, current.permission ?? [])
        const mode = yield* permission.getMode(ctx.sessionID)
        return policyFor(rules, mode)
      })

    const execute = Effect.fn("AgentsTool.execute")(function* (params: Parameters, ctx: Tool.Context) {
      const cfgInfo = yield* config.get()
      const parsed = parseSettings(cfgInfo.agents)
      if (!parsed.ok) return yield* Effect.fail(new Error(parsed.message))
      const request = yield* requestOf(params)
      const ask = askFor(params)
      if (ask) {
        yield* ctx.ask({
          permission: "agents",
          patterns: [ask.pattern],
          always: [],
          metadata: { action: ask.pattern, target: ask.target, prompt: (params.prompt ?? "").slice(0, PREVIEW) },
        })
      }
      const ins = yield* InstanceState.context
      const client = yield* Effect.tryPromise({
        try: () => openClient({ signal: ctx.abort }),
        catch: (error) => (error instanceof Error ? error : new Error(String(error))),
      })
      try {
        const output = yield* dispatch(
          {
            client,
            directory: ins.directory,
            settings: parsed.value,
            signal: ctx.abort,
            policyFor: () => policyOf(ctx),
            started: (job, after) =>
              followInBackground({
                job,
                after,
                notify: (notice) => void bridge.promise(toast(notice)),
                onError: (error) => void bridge.promise(Effect.logWarning("agents: following a job failed", { error })),
              }),
          },
          request,
        )
        return yield* format(ctx, params, output)
      } finally {
        yield* Effect.promise(() => client.close())
      }
    })

    const format = (ctx: Tool.Context, params: Parameters, value: unknown) =>
      Effect.gen(function* () {
        const info = yield* agent.get(ctx.agent)
        const out = yield* truncate.output(JSON.stringify(value, null, 2), {}, info)
        return { title: `agents ${params.action}`, metadata: { truncated: out.truncated }, output: out.content }
      })

    return {
      description: DESCRIPTION,
      parameters: Parameters,
      execute: (params: Parameters, ctx: Tool.Context) => execute(params, ctx).pipe(Effect.orDie),
    }
  }),
)
