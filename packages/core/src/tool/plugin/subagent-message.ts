export * as SubagentMessageTool from "./subagent-message.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import type { SessionHooks } from "@yukioshi/plugin/effect/session"
import { Tool } from "@yukioshi/schema/tool"
import { Effect, Schema } from "effect"
import { Agent } from "../../agent.js"
import { Config } from "../../config.js"
import { Job } from "../../job.js"
import { Permission } from "../../permission.js"
import { Session } from "../../session.js"
import { SessionSchema } from "../../session/schema.js"
import { SubagentDepth } from "../../session/subagent-depth.js"
import { SubagentJob } from "../../session/subagent-job.js"

// Sends a follow-up message to a subagent started earlier in this session. Offered only while
// `subagents.background` is on. The reply comes back as a <background-result kind="subagent"> message, like any
// background subagent, so the tool never waits and never polls.

export const name = "task_message"

export const Input = Schema.Struct({
  task_id: Schema.String.annotate({
    description:
      "The sessionID of the subagent (the id in its result), or its agent name when only one subagent of that name exists in this session",
  }),
  message: Schema.String.annotate({ description: "The follow-up message for the subagent" }),
})

export const Output = Schema.Struct({
  sessionID: SessionSchema.ID,
  status: Schema.Literal("running"),
  output: Schema.String,
})

export const description = [
  "Send a follow-up message to a subagent you started earlier, running or finished, and resume it.",
  "Identify it by task_id (the sessionID in its result), or by the agent name when only one subagent of that name exists in this session.",
  "The reply is delivered to you automatically when the subagent goes idle; do not poll for it.",
].join(" ")

export const Plugin = {
  id: "yukioshi.tool.subagent-message",
  effect: Effect.fn("SubagentMessageTool.Plugin")(function* (ctx: Context) {
    const sessions = yield* Session.Service
    const jobs = yield* Job.Service
    const agents = yield* Agent.Service
    const config = yield* Config.Service
    const permission = yield* Permission.Service
    const subagents = yield* SubagentJob.Service

    const execute = Effect.fn("SubagentMessageTool.execute")(function* (
      input: Schema.Schema.Type<typeof Input>,
      context: Tool.Context,
    ) {
      const cfg = Config.latest(yield* config.entries(), "subagents")
      if (cfg?.background !== true)
        return yield* new ToolFailure({
          message: 'task_message needs background subagents. Turn them on with "subagents": { "background": true } in the config.',
        })

      const parent = yield* sessions
        .get(context.sessionID)
        .pipe(
          Effect.mapError(
            (error) => new ToolFailure({ message: `Parent session not found: ${context.sessionID}`, error }),
          ),
        )
      const limit = yield* SubagentDepth.reached(parent, sessions, config).pipe(
        Effect.mapError((error) => new ToolFailure({ message: `Parent session not found: ${error.sessionID}`, error })),
      )
      if (limit !== undefined)
        return yield* new ToolFailure({
          message: `Subagents cannot message other subagents here (subagent_depth is ${limit}).`,
        })

      const page = yield* sessions
        .list({ parentID: context.sessionID, order: "desc" })
        .pipe(Effect.mapError((error) => new ToolFailure({ message: "Failed to list subagents", error })))
      const children = page.data
      const byID = children.filter((child) => child.id === input.task_id)
      const matches = byID.length > 0 ? byID : children.filter((child) => child.agent === input.task_id)
      if (matches.length === 0) return yield* new ToolFailure({ message: `Unknown task_id: ${input.task_id}` })
      if (matches.length > 1)
        return yield* new ToolFailure({
          message: `More than one subagent is named ${input.task_id}; pass one of these task_ids: ${matches
            .map((child) => child.id)
            .join(", ")}`,
        })
      const target = matches[0]!
      const agent = target.agent === undefined ? undefined : yield* agents.resolve(target.agent)
      if (agent === undefined) return yield* new ToolFailure({ message: `Unknown agent for ${target.id}` })

      yield* permission
        .assert({
          action: name,
          resources: [agent.id],
          save: [],
          ...Permission.invocation(context),
        })
        .pipe(Effect.mapError((error) => new ToolFailure({ message: `Message denied: ${agent.id}`, error })))

      yield* context.progress({ sessionID: target.id, status: "running" })

      // A running child gets the message queued; a finished one is resumed as a new background job. Same as
      // `subagent` with a sessionID and background: true.
      const running =
        (yield* sessions.active).has(target.id) || (yield* jobs.get(target.id))?.status === "running"
      yield* sessions
        .prompt({
          sessionID: target.id,
          text: input.message,
          ...(running ? {} : { resume: false }),
        })
        .pipe(
          Effect.mapError((error) => new ToolFailure({ message: `Failed to prompt subagent: ${target.id}`, error })),
        )
      yield* subagents.start({
        kind: "subagent" as const,
        parentSessionID: context.sessionID,
        childSessionID: target.id,
        agent: agent.name,
        description: target.title ?? agent.name,
      })

      const summary = running ? "Message queued for the running subagent" : "Subagent resumed with your message"
      return {
        sessionID: target.id,
        status: "running" as const,
        output: [
          `${summary} (sessionID: ${target.id}).`,
          "The reply is delivered to you automatically when the subagent goes idle. DO NOT sleep or poll for it.",
        ].join("\n"),
      }
    })

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          options: { codemode: false },
          description,
          input: Input,
          output: Output,
          execute: (input, context) =>
            execute(input, context).pipe(
              Effect.map((output) => ({
                output,
                content: output.output,
                metadata: { sessionID: output.sessionID, status: output.status },
              })),
            ),
        }),
      )
      .pipe(Effect.orDie)

    // Offered only while the config allows background subagents.
    const hook = (event: SessionHooks["context"]) =>
      Effect.gen(function* () {
        const cfg = Config.latest(yield* config.entries(), "subagents")
        if (cfg?.background !== true) delete event.tools[name]
      })
    yield* ctx.session.hook("context", hook)
    yield* ctx.session.hook("compaction", hook)
    yield* ctx.session.hook("generate", hook)
  }),
}
