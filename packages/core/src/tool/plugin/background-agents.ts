export * as BackgroundAgentsTools from "./background-agents.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Global } from "@yukioshi/util/global"
import { Effect, Schema } from "effect"
import { Agent } from "../../agent.js"
import { briefAnswer, type Brief } from "../../background-agents/answer.js"
import { PermissionMode, PLAN_REFUSAL, type Mode } from "../../permission/mode.js"
import { Permission } from "../../permission.js"
import { SessionStore } from "../../session/store.js"
import { ConfigUntrusted } from "../../config/untrusted.js"
import { ProjectTrust } from "../../project/trust.js"
import { Service as BackgroundAgents, type Interface, type Settings } from "../../background-agents/interface.js"
import { networkOf, policyOf } from "../../background-agents/setup.js"
import type { Policy } from "@yukioshi/agents/types"

// The `agents` tool: the model starts, messages, waits for, reads and stops background coding agents. A thin front for
// BackgroundAgents. Each start, send and stop is a permission request (action "agents") through the session's
// permission service, like any other tool. The child's policy is computed from the session's mode and rules, so it is
// never looser than the session. Registered only when the feature is on, the backend program exists, and the project
// is trusted: an untrusted project gets no such tool.

const DESCRIPTION = "Start and steer coding agents (Claude Code, Codex, Antigravity, OpenCode) that work in the background on this project.\n\n- start: begin a job with a prompt. It returns the job id at once and the agent keeps working on its own. The user is told when the job needs an answer or has ended.\n- send: give a running job a message, or queue one for after its current turn.\n- wait: return when one of the jobs needs an answer or has ended, or after the seconds given.\n- read: the state and the result of a job so far.\n- stop: end a job.\n\nAnswers to a job's questions and permission requests come from the user only. Tell the user when a job needs an answer, and do not try to answer it yourself. Starting and messaging a job ask the user for permission first."

const MAX_WAIT_SECONDS = 300
const PERMISSION = "agents"

export const Parameters = Schema.Struct({
  action: Schema.Literals(["start", "send", "wait", "read", "stop"]).annotate({
    description:
      "start: begin a job and get its id at once. send: give a running job a message. wait: return when a job needs an answer or has ended, or after seconds. read: state, requests and result of a job. stop: end a job.",
  }),
  prompt: Schema.optional(Schema.String).annotate({
    description: "The task for start, or the message for send.",
  }),
  agent: Schema.optional(Schema.Literals(["auto", "claude", "codex", "antigravity", "agy", "opencode"])).annotate({
    description: "The agent for start: antigravity or agy (the same agent). auto (default) picks one that has quota left.",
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
  network: Schema.optional(Schema.Literals(["off", "service"])).annotate({
    description:
      "For start: off (no network) or service (only the hosts the agent needs). Default: the user's setting, which is service unless they changed it. Full network is the user's own choice: ask them, do not ask for it here.",
  }),
})
export type Parameters = Schema.Schema.Type<typeof Parameters>

export const Output = Schema.String

const failure = (message: string) => new ToolFailure({ message })

/** The permission check of one action. Plan mode lets a job start, and stop, only when the rules do not deny it. */
export type Gate = Pick<Permission.Interface, "assert" | "assertNotDenied">
export interface GateInput {
  readonly action: "start" | "send" | "stop"
  readonly mode: Mode
  readonly job?: string
  readonly preview: string
  readonly invocation: ReturnType<typeof Permission.invocation>
}

/**
 * Asks the session's permission service for one action of the agents tool, by the session's mode. Plan mode refuses to
 * send, because a message can steer a job that writes; a new job may start, read-only, because the policy given to it
 * allows nothing else. Any other mode asks through the permission service as usual.
 */
export const gate = (permission: Gate, input: GateInput): Effect.Effect<void, ToolFailure> => {
  const request = {
    action: PERMISSION,
    resources: [input.action],
    metadata: { job: input.job ?? null, preview: input.preview },
    ...input.invocation,
  }
  const toFailure = (error: { readonly _tag?: string; readonly message?: string }) =>
    failure(error.message ?? "The agents tool was refused.")
  if (input.mode === "plan") {
    if (input.action === "send") return Effect.fail(failure(PLAN_REFUSAL))
    return permission.assertNotDenied(request).pipe(Effect.mapError(toFailure))
  }
  return permission.assert(request).pipe(Effect.mapError(toFailure))
}

const trustedProject = (directory: string, repository: string | undefined, stateDir: string) =>
  ProjectTrust.canonical(ConfigUntrusted.trustRoot(directory, repository))
    .then((canonical) => ProjectTrust.status(canonical, stateDir))
    .then((status) => status === "trusted", () => false)

export const Plugin = {
  id: "yukioshi.tool.background-agents",
  effect: Effect.fn("BackgroundAgentsTools.Plugin")(function* (ctx: Context) {
    const service: Interface = yield* BackgroundAgents
    if (!service.available) return
    const settings: Settings = yield* service.settings.pipe(Effect.orDie)
    if (!settings.enabled) return
    const global = yield* Global.Service
    const trusted = yield* Effect.promise(() =>
      trustedProject(
        ctx.location.directory,
        ctx.location.project.id === "global" ? undefined : ctx.location.project.directory,
        global.state,
      ),
    )
    if (!trusted) return
    const permission = yield* Permission.Service
    const sessions = yield* SessionStore.Service
    const agent = yield* Agent.Service

    const rulesOf = (agentID: string) =>
      agent.get(agentID as never).pipe(Effect.map((info) => info?.permissions ?? []))
    const modeOf = (sessionID: string) =>
      PermissionMode.resolve(
        (id) => sessions.get(id as never).pipe(Effect.orElseSucceed(() => undefined)),
        sessionID as never,
      )

    yield* ctx.tool
      .transform((editor) => {
        editor.add({
          name: "agents",
          description: DESCRIPTION,
          input: Parameters,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            Effect.gen(function* () {
              const mode = yield* modeOf(context.sessionID)
              // The model can ask for off or service, never more than the user's setting: full is the user's own choice.
              const network = networkOf(settings, input.network, false)
              const policy = policyOf(yield* rulesOf(context.agent), mode, network)
              const value = yield* call(service, input, policy, (action, preview, job) =>
                gate(permission, { action, mode, job, preview, invocation: Permission.invocation(context) }),
              )
              return { output: briefAnswer(input.action, value as Brief) }
            }),
        })
      })
      .pipe(Effect.orDie)
  }),
}

/**
 * One call of the tool. Each start, send and stop first passes its gate. The gate is a parameter so the routing can be
 * tested without a permission service.
 */
export function call(
  service: Interface,
  params: Parameters,
  policy: Policy,
  check: (action: "start" | "send" | "stop", preview: string, job?: string) => Effect.Effect<void, ToolFailure>,
): Effect.Effect<unknown, ToolFailure> {
  const need = (value: string | undefined, name: string) =>
    value === undefined || value === "" ? Effect.fail(failure(`${params.action} needs ${name}.`)) : Effect.succeed(value)
  const run = (effect: Effect.Effect<unknown, { readonly message: string }>) =>
    effect.pipe(Effect.mapError((error) => failure(error.message)))
  switch (params.action) {
    case "start":
      return Effect.gen(function* () {
        const prompt = yield* need(params.prompt, "a prompt")
        yield* check("start", prompt)
        const agent = params.agent === "agy" ? "antigravity" : params.agent
        return yield* run(service.start({ prompt, agent, title: params.title, worktree: params.worktree }, policy))
      })
    case "send":
      return Effect.gen(function* () {
        const job = yield* need(params.job, "a job id")
        const text = yield* need(params.prompt, "a message")
        yield* check("send", text, job)
        return yield* run(service.send(job, text, params.mode ?? "steer", policy))
      })
    case "wait":
      return run(service.wait(params.jobs ?? [], Math.min(params.seconds ?? 60, MAX_WAIT_SECONDS)))
    case "read":
      return Effect.gen(function* () {
        const job = yield* need(params.job, "a job id")
        return yield* run(service.status(job))
      })
    case "stop":
      return Effect.gen(function* () {
        const job = yield* need(params.job, "a job id")
        yield* check("stop", job, job)
        return yield* run(service.stop(job))
      })
  }
}
