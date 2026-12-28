export * as SubagentTool from "./subagent.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import type { SessionHooks } from "@yukioshi/plugin/effect/session"
import { Tool } from "@yukioshi/schema/tool"
import { Effect, Exit, Predicate, Result, Schema } from "effect"
import { localID } from "@yukioshi/schema/environment"
import { AbsolutePath } from "../../schema.js"
import { Agent } from "../../agent.js"
import { Config } from "../../config.js"
import { Job } from "../../job.js"
import { Model } from "../../model.js"
import { Permission } from "../../permission.js"
import { Session } from "../../session.js"
import { SessionSchema } from "../../session/schema.js"
import { SubagentReport } from "../../session/subagent-report.js"
import { SubagentCompletion } from "../../session/subagent-completion.js"
import { SubagentDepth } from "../../session/subagent-depth.js"
import { SubagentJob } from "../../session/subagent-job.js"
import { Flag } from "../../flag.js"
import { Git } from "../../git.js"
import { Slug } from "../../util/slug.js"

export const name = "subagent"
/** Runs several subagents together and waits for all of them. */
export const parallelName = "task_parallel"
/** The most subagents one task_parallel call may run. */
export const PARALLEL_LIMIT = 8

// A forked child never starts subagents, itself included, whatever its depth allows.
const FORK_DENIES = [
  { action: name, resource: "*", effect: "deny" as const },
  { action: parallelName, resource: "*", effect: "deny" as const },
]

// A subagent keeps its parent's denials and outside-folder rules, never the parent's grants: its own agent decides what it may do.
export const inheritedRules = <T extends { readonly action: string; readonly effect: string }>(
  rules: readonly T[] = [],
) => rules.filter((rule) => rule.effect === "deny" || rule.action === "external_directory")

export const backgroundResult = (sessionID: SessionSchema.ID, join = false) => ({
  sessionID,
  status: "running" as const,
  output: [
    join
      ? `The subagent is working in the background (sessionID: ${sessionID}). You will receive a <background-result kind="subagent"> message when it goes idle.`
      : `The subagent is working in the background (sessionID: ${sessionID}). You will receive a <background-result kind="subagent"> message when it goes idle, and again after each later round of work.`,
    "DO NOT sleep, poll, proactively check on its progress, or duplicate this subagent's work.",
    "Work on non-overlapping tasks, or briefly tell the user what you launched and end your response.",
    "To send it follow-ups or change its instructions while it runs, call subagent again with this sessionID.",
  ].join("\n"),
})

const TaskFields = {
  agent: Schema.String.annotate({
    description:
      "The type of specialized agent to use for this task. If the user asks for a subagent by a name that is not one of the available subagents, they most likely mean a model: pick a suitable agent and pass the name through the model parameter instead.",
  }),
  description: Schema.String.annotate({ description: "A short 3-5 word label for the task, displayed to the user" }),
  prompt: Schema.String.annotate({ description: "The task for the subagent to perform" }),
  model: Schema.optionalKey(Schema.String).annotate({
    description:
      'NEVER set this unless the user explicitly asks for a particular model or variant. It must be a chat model; image and decision models can\'t run subagents. The value is written as "providerID/modelID", or "providerID/modelID#variant" to include a variant. Do not guess the ID: look the model up with the models tool, filtering to your own provider first.',
  }),
}

const WorktreeField = Schema.optionalKey(Schema.Boolean).annotate({
  description:
    "Run the subagent in its own git worktree, on a branch of its own, so its edits do not touch this checkout. The worktree is removed when the subagent changed nothing; otherwise it is kept and named in the answer. Needs a git project, and a new subagent in the foreground (not background, not fork).",
})

export const Input = Schema.Struct({
  ...TaskFields,
  worktree: WorktreeField,
  sessionID: Schema.optionalKey(SessionSchema.ID).annotate({
    description: "Send a follow-up to an existing subagent, running or finished. Omit to start a new one.",
  }),
  background: Schema.optionalKey(Schema.Boolean).annotate({
    description:
      "Run the subagent in the background: the call returns at once with its sessionID, and you receive a <background-result> message when it goes idle. Only when the config allows background subagents. Omit it to wait for the answer.",
  }),
  fork: Schema.optionalKey(Schema.Boolean).annotate({
    description:
      "Start the subagent with a copy of this conversation so far instead of a blank context. Only when the config allows fork subagents, and only for a new subagent (not with sessionID).",
  }),
})

export const Output = Schema.Struct({
  sessionID: SessionSchema.ID,
  status: Schema.Union([Schema.Literal("running"), Schema.Literal("completed")]),
  output: Schema.String,
})

export const ParallelInput = Schema.Struct({
  tasks: Schema.Array(Schema.Struct({ ...TaskFields, worktree: WorktreeField })).annotate({
    description: `The subagents to run together, at most ${PARALLEL_LIMIT}. Each starts with a blank context.`,
  }),
})

export const ParallelOutput = Schema.Struct({
  output: Schema.String,
})

export const description = (join = false, options: { readonly background?: boolean; readonly fork?: boolean } = {}) =>
  [
    "Spawns an agent in a child session to work on the specified task and waits for its final answer, which is returned as the result.",
    "New child sessions start with fresh context, so include all relevant context and instructions when you don't pass a sessionID.",
    "Pass the returned sessionID to continue that specific child conversation.",
    ...(options.background
      ? [
          join
            ? 'With background: true the call returns at once with the sessionID instead, and you receive a `<background-result kind="subagent">` message when the child goes idle. Do not sleep, poll, or proactively check on the child\'s progress; keep working on non-overlapping tasks.'
            : 'With background: true the call returns at once with the sessionID instead, and you receive a `<background-result kind="subagent">` message each time the child goes idle, including after later work. Do not sleep, poll, or proactively check on the child\'s progress.',
        ]
      : []),
    ...(options.fork
      ? [
          "With fork: true the child starts with a copy of this conversation so far (the same system prompt and tools) instead of a blank context. A forked child cannot start subagents.",
        ]
      : []),
  ].join("\n")

export const parallelDescription = [
  `Runs up to ${PARALLEL_LIMIT} subagents together, each in its own child session with a fresh context, and waits for all of them.`,
  "Each task takes the agent, description, prompt and model fields that subagent takes. One failed task does not stop the others: its error is reported in its place.",
].join("\n")

const messageOf = (error: unknown) =>
  error instanceof Error
    ? error.message
    : String((error as { readonly message?: unknown } | undefined)?.message ?? error)

export const Plugin = {
  id: "yukioshi.tool.subagent",
  effect: Effect.fn("SubagentTool.Plugin")(function* (ctx: Context) {
    const sessions = yield* Session.Service
    const jobs = yield* Job.Service
    const agents = yield* Agent.Service
    const config = yield* Config.Service
    const flags = yield* Flag.Service
    const permission = yield* Permission.Service
    const models = yield* Model.Service
    const subagents = yield* SubagentJob.Service
    const git = yield* Git.Service

    const resolveModel = (input: string) => resolveModelRef(models, input)
    const latestAssistant = (sessionID: SessionSchema.ID) =>
      sessions.messages({ sessionID, order: "desc", type: "assistant", limit: 1 }).pipe(
        Effect.map((messages) => messages.find((message) => message.type === "assistant")),
        Effect.mapError((error) => new ToolFailure({ message: `Subagent session not found: ${sessionID}`, error })),
      )

    // A fork copies the parent's history up to the call (exclusive), so the call that is running is not in it.
    const forkChild = Effect.fn("SubagentTool.fork")(function* (context: Tool.Context, override?: Model.Ref) {
      const forked = yield* sessions
        .fork({ sessionID: context.sessionID, before: context.messageID, child: true })
        .pipe(
          Effect.mapError(
            (error) => new ToolFailure({ message: `Cannot fork this conversation: ${context.sessionID}`, error }),
          ),
        )
      yield* sessions
        .setPermissions({ sessionID: forked.id, permissions: [...inheritedRules(forked.permissions), ...FORK_DENIES] })
        .pipe(
          Effect.mapError((error) => new ToolFailure({ message: `Failed to restrict fork: ${forked.id}`, error })),
        )
      if (override !== undefined)
        yield* sessions.switchModel({ sessionID: forked.id, model: override }).pipe(
          Effect.mapError((error) => new ToolFailure({ message: `Failed to switch fork model: ${forked.id}`, error })),
        )
      return forked
    })

    // A git worktree of the project on a branch of its own, for a subagent that asked for isolation.
    const isolate = Effect.fn("SubagentTool.isolate")(function* (
      projectID: SessionSchema.Info["projectID"],
      label: string,
      context: Tool.Context,
    ) {
      yield* permission
        .assert({ action: parallelName, resources: ["worktree"], save: [], ...Permission.invocation(context) })
        .pipe(Effect.mapError((error) => new ToolFailure({ message: "worktree denied", error })))
      const created = yield* ctx.worktree.create({ projectID, name: Slug.create() }).pipe(
        Effect.mapError((error) => new ToolFailure({ message: `Unable to create a worktree for ${label}`, error })),
      )
      return { ...created, start: yield* git.worktree.contents(created.directory) }
    })

    // A finished subagent's worktree is removed only when it holds no work; otherwise it is kept and named.
    const settle = Effect.fn("SubagentTool.settle")(function* (
      projectID: SessionSchema.Info["projectID"],
      worktree: { readonly directory: AbsolutePath; readonly start: Git.WorktreeContents },
    ) {
      const removed =
        !Git.holdsWork(worktree.start, yield* git.worktree.contents(worktree.directory)) &&
        (yield* ctx.worktree
          .remove({ projectID, directory: worktree.directory, force: false })
          .pipe(Effect.as(true), Effect.orElseSucceed(() => false)))
      if (removed) return "The worktree had no changes and was removed."
      const folder = worktree.directory.split(/[\\/]/).pop()
      return `The worktree keeps this subagent's changes: ${worktree.directory} (branch yukioshi/${folder}). Review them with git -C ${JSON.stringify(worktree.directory)} status and diff, and bring in what is wanted.`
    })

    // One subagent: starts it (or continues the one named by sessionID), then waits for its answer unless it runs
    // in the background. Used by the subagent tool and once per task by task_parallel.
    const launch = Effect.fn("SubagentTool.launch")(function* (
      input: Schema.Schema.Type<typeof Input>,
      context: Tool.Context,
    ) {
      const cfg = Config.latest(yield* config.entries(), "subagents")
      if (input.background === true && cfg?.background !== true)
        return yield* new ToolFailure({
          message: 'Background subagents are off. Turn them on with "subagents": { "background": true } in the config.',
        })
      const fork = input.fork === true
      if (fork && cfg?.fork !== true)
        return yield* new ToolFailure({
          message: 'Fork subagents are off. Turn them on with "subagents": { "fork": true } in the config.',
        })
      if (fork && input.sessionID !== undefined)
        return yield* new ToolFailure({ message: "A fork starts a new subagent; send follow-ups to it without fork." })
      if (input.worktree === true && input.sessionID !== undefined)
        return yield* new ToolFailure({
          message: "A follow-up keeps the worktree its subagent started in; worktree applies to a new subagent.",
        })
      if (input.worktree === true && (input.background === true || fork))
        return yield* new ToolFailure({
          message: "A worktree subagent runs in the foreground with a blank context: drop background or fork.",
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
          message: `Subagent depth limit reached (${limit}). Increase "experimental.subagent_depth" to allow nested subagents.`,
        })
      const agent = yield* agents.resolve(input.agent)
      if (agent === undefined) return yield* new ToolFailure({ message: `Unknown agent: ${input.agent}` })
      if (agent.mode === "primary")
        return yield* new ToolFailure({ message: `Agent ${input.agent} cannot run as a subagent` })
      yield* permission
        .assert({
          action: name,
          resources: [agent.id],
          save: [agent.id],
          ...Permission.invocation(context),
        })
        .pipe(Effect.mapError((error) => new ToolFailure({ message: `Subagent denied: ${agent.id}`, error })))

      const existing =
        input.sessionID === undefined
          ? undefined
          : yield* sessions
              .get(input.sessionID)
              .pipe(
                Effect.mapError(
                  (error) => new ToolFailure({ message: `Subagent session not found: ${input.sessionID}`, error }),
                ),
              )
      if (existing !== undefined && existing.parentID !== context.sessionID)
        return yield* new ToolFailure({
          message: `Session ${existing.id} is not a child of the current session`,
        })
      const override = input.model === undefined ? undefined : yield* resolveModel(input.model)
      // Continuing with a different agent switches the child, mirroring create semantics
      // where an explicit model wins over the agent's configured model, which wins over the inherited one.
      if (existing !== undefined) {
        const switched = existing.agent !== agent.id
        const model = override ?? (switched ? agent.model : undefined)
        yield* Effect.all([
          switched ? sessions.switchAgent({ sessionID: existing.id, agent: agent.id }) : Effect.void,
          model === undefined ? Effect.void : sessions.switchModel({ sessionID: existing.id, model }),
        ]).pipe(
          Effect.mapError(
            (error) => new ToolFailure({ message: `Failed to switch subagent session: ${existing.id}`, error }),
          ),
        )
      }

      // A subagent is an independent conversation; don't implicitly inherit persistent reasoning.
      const inherited =
        parent.model?.variant === "persistent"
          ? Model.Ref.make({ id: parent.model.id, providerID: parent.model.providerID })
          : parent.model
      const model = override ?? agent.model ?? inherited
      // The worktree exists before the child, so a failure leaves nothing behind.
      const worktree =
        existing === undefined && input.worktree === true
          ? yield* isolate(parent.projectID, input.description, context)
          : undefined
      const child =
        existing ??
        (fork
          ? yield* forkChild(context, override)
          : yield* sessions
              .create({
                parentID: context.sessionID,
                title: input.description,
                agent: agent.id,
                model,
                permissions: inheritedRules(parent.permissions),
                ...(worktree === undefined
                  ? {}
                  : { cwd: { absolute: worktree.directory, environment: { id: localID } } }),
              })
              .pipe(
                Effect.mapError(
                  (error) =>
                    new ToolFailure({
                      message:
                        error._tag === "Session.FolderNotFoundError"
                          ? error.message
                          : `Parent session not found: ${context.sessionID}`,
                      error,
                    }),
                ),
              ))

      const text =
        existing !== undefined
          ? input.prompt
          : fork
            ? [
                "You are a subagent forked from this conversation. The messages above are the parent's history; do only the task below.",
                input.prompt,
              ].join("\n")
            : ["You are a subagent spawned by another session.", input.prompt].join("\n")

      yield* context.progress({ sessionID: child.id, status: "running" })

      if (input.background === true) {
        // A child that is not draining yet must be admitted without waking: the job's resume
        // owns the start, so the period cannot run before its boundary is registered.
        const running =
          existing !== undefined &&
          ((yield* sessions.active).has(existing.id) || (yield* jobs.get(existing.id))?.status === "running")
        yield* sessions
          .prompt({
            sessionID: child.id,
            text,
            ...(running ? {} : { resume: false }),
          })
          .pipe(
            Effect.mapError((error) => new ToolFailure({ message: `Failed to prompt subagent: ${child.id}`, error })),
          )

        const recovery = {
          kind: "subagent" as const,
          parentSessionID: context.sessionID,
          childSessionID: child.id,
          agent: agent.name,
          description: input.description,
        }
        yield* subagents.start(recovery)
        return backgroundResult(child.id, flags.current().subagent_join.enabled)
      }

      const foreground = Effect.fn("SubagentTool.wait")(function* () {
        // Waited for: wake the child, join its run, and return its last answer. Interrupting this call stops the child.
        const cursor = (yield* latestAssistant(child.id))?.id
        yield* sessions
          .prompt({ sessionID: child.id, text })
          .pipe(Effect.mapError((error) => new ToolFailure({ message: `Failed to prompt subagent: ${child.id}`, error })))
        const reply = yield* sessions.resume(child.id).pipe(
          Effect.mapError((error) => new ToolFailure({ message: `Subagent failed (sessionID: ${child.id})`, error })),
          Effect.flatMap(() => latestAssistant(child.id)),
          Effect.onInterrupt(() => sessions.interrupt(child.id).pipe(Effect.asVoid)),
        )
        if (reply === undefined || reply.id === cursor)
          return yield* new ToolFailure({ message: `Subagent gave no answer (sessionID: ${child.id})` })
        if (reply.type === "assistant" && reply.error !== undefined)
          return yield* new ToolFailure({
            message: `Subagent failed (sessionID: ${child.id}): ${reply.error.message}`,
          })
        return {
          sessionID: child.id,
          status: "completed" as const,
          output: SubagentReport.mark(SubagentCompletion.text(reply)),
        }
      })
      if (worktree === undefined) return yield* foreground()
      const exit = yield* Effect.exit(foreground())
      const note = yield* settle(parent.projectID, worktree)
      if (Exit.isFailure(exit)) return yield* Effect.failCause(exit.cause)
      return { ...exit.value, output: `${exit.value.output}\n\n${note}` }
    })

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          options: { codemode: false },
          description: description(flags.current().subagent_join.enabled),
          input: Input,
          output: Output,
          execute: (input, context) =>
            launch(input, context).pipe(
              Effect.map((output) => ({
                output,
                content: output.output,
                metadata: { sessionID: output.sessionID, status: output.status },
              })),
            ),
        }),
      )
      .pipe(Effect.orDie)

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name: parallelName,
          options: { codemode: false },
          description: parallelDescription,
          input: ParallelInput,
          output: ParallelOutput,
          execute: (input, context) =>
            Effect.gen(function* () {
              const cfg = Config.latest(yield* config.entries(), "subagents")
              if (cfg?.parallel !== true)
                return yield* new ToolFailure({
                  message: 'task_parallel is off. Turn it on with "subagents": { "parallel": true } in the config.',
                })
              if (input.tasks.length < 1 || input.tasks.length > PARALLEL_LIMIT)
                return yield* new ToolFailure({
                  message: `task_parallel takes 1 to ${PARALLEL_LIMIT} tasks, not ${input.tasks.length}.`,
                })
              yield* permission
                .assert({
                  action: parallelName,
                  resources: [...new Set(input.tasks.map((task) => task.agent))],
                  save: [],
                  ...Permission.invocation(context),
                })
                .pipe(Effect.mapError((error) => new ToolFailure({ message: "task_parallel denied", error })))
              // Every task runs its own child; a failure is kept in its place, so the others still return.
              const results = yield* Effect.forEach(
                input.tasks,
                (task) => launch({ ...task, background: false, fork: false }, context).pipe(Effect.result),
                { concurrency: PARALLEL_LIMIT },
              )
              const text = results
                .map((result, index) => {
                  const task = input.tasks[index]!
                  return Result.isSuccess(result)
                    ? `## ${task.description} (sessionID: ${result.success.sessionID})\n${result.success.output}`
                    : `## ${task.description} (failed)\n${messageOf(result.failure)}`
                })
                .join("\n\n")
              return {
                output: { output: text },
                content: text,
                metadata: { count: input.tasks.length },
              }
            }),
        }),
      )
      .pipe(Effect.orDie)

    yield* ctx.tool.hook("execute.before", (event) =>
      Effect.sync(() => {
        if (event.tool !== name || !Predicate.isObject(event.input)) return
        if (event.input.model !== "" && event.input.sessionID !== "") return
        const input = { ...event.input }
        if (input.model === "") delete input.model
        if (input.sessionID === "") delete input.sessionID
        event.input = input
      }),
    )

    const hook = (event: SessionHooks["context"]) =>
      Effect.gen(function* () {
        const cfg = Config.latest(yield* config.entries(), "subagents")
        // task_parallel is offered only while the config allows it.
        if (cfg?.parallel !== true) delete event.tools[parallelName]
        const tool = event.tools[name]
        if (!tool) return
        // The background option is not in the schema while background subagents are off.
        if (cfg?.background !== true) {
          const schema = tool.input as { properties?: Record<string, unknown>; required?: string[] }
          const { background: _off, ...properties } = schema.properties ?? {}
          tool.input = {
            ...schema,
            properties,
            ...(schema.required ? { required: schema.required.filter((key) => key !== "background") } : {}),
          } as typeof tool.input
        }
        const base = description(flags.current().subagent_join.enabled, {
          background: cfg?.background === true,
          fork: cfg?.fork === true,
        })
        const selected = yield* agents.resolve(event.agent)
        if (!selected) return
        const available = (yield* agents.list())
          .filter(
            (agent) =>
              agent.mode !== "primary" &&
              !agent.hidden &&
              Permission.evaluate(name, agent.id, selected.permissions).effect !== "deny",
          )
          .toSorted((a, b) => a.id.localeCompare(b.id))
        tool.description =
          available.length === 0
            ? base
            : [
                base,
                "",
                "Available subagents:",
                ...available.map(
                  (agent) =>
                    `- ${agent.id}: ${agent.description ?? "This subagent should only be called when explicitly requested."}`,
                ),
              ].join("\n")
      })
    yield* ctx.session.hook("context", hook)
    yield* ctx.session.hook("compaction", hook)
    yield* ctx.session.hook("generate", hook)
  }),
}

/** A model a caller named as "providerID/modelID" or "providerID/modelID#variant", checked to be an available chat model. */
export const resolveModelRef = Effect.fn("SubagentTool.resolveModel")(function* (
  models: Model.Interface,
  input: string,
) {
  return yield* Model.resolveRef(models, input).pipe(
    Effect.mapError((error) => new ToolFailure({ message: error.reason })),
  )
})
