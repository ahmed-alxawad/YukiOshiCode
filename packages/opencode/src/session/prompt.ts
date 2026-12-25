import { LayerNode } from "@yukioshi/core/effect/layer-node"
import { PermissionV1 } from "@yukioshi/core/v1/permission"
import path from "path"
import { SessionV1 } from "@yukioshi/core/v1/session"
import os from "os"
import { SessionID, MessageID, PartID } from "./schema"
import { MessageV2 } from "./message-v2"
import { SessionRevert } from "./revert"
import { Session } from "./session"
import { Agent } from "../agent/agent"
import * as Mode from "../agent/mode"
import { SessionGoal } from "./goal"
import { SessionLearning } from "./learning"
import { SessionRepoMap } from "./repo-map"
import { LearnedSkills } from "../skill/learned"
import { SessionRepeat } from "./repeat"
import { TuiEvent } from "@/server/tui-event"
import { SessionFallback } from "./fallback"
import * as RunningTurns from "./running"
import { isRecord } from "@/util/record"
import { Provider } from "@/provider/provider"
import { Redact } from "@yukioshi/core/redact"

import { type Tool as AITool, tool, jsonSchema } from "ai"
import type { JSONSchema7 } from "@ai-sdk/provider"
import { SessionCompaction } from "./compaction"
import { SystemPrompt } from "./system"
import { Instruction } from "./instruction"
import { Plugin } from "../plugin"
import { MAX_STEPS_PROMPT } from "@yukioshi/core/session/runner/max-steps"
import { ToolRegistry } from "@/tool/registry"
import { Hooks } from "@/hooks"
import { MCP } from "../mcp"
import { LSP } from "@/lsp/lsp"
import { ulid } from "ulid"
import { ChildProcess, ChildProcessSpawner } from "effect/unstable/process"
import { CrossSpawnSpawner } from "@yukioshi/core/cross-spawn-spawner"
import * as Stream from "effect/Stream"
import { Command } from "../command"
import { pathToFileURL, fileURLToPath } from "url"
import { Config } from "@/config/config"
import { ConfigMarkdown } from "@/config/markdown"
import { SessionSummary } from "./summary"
import { NamedError } from "@yukioshi/core/util/error"
import { SessionProcessor } from "./processor"
import { Tool } from "@/tool/tool"
import { Permission } from "@/permission"
import { PermissionReview } from "@/permission/review"
import { SessionStatus } from "./status"
import { LLM } from "./llm"
import { Shell } from "@yukioshi/core/shell"
import { ShellID } from "@/tool/shell/id"
import { authorizeCommand } from "@/tool/shell"
import { sandboxProfile } from "@/tool/sandbox-profile"
import * as Sandbox from "@yukioshi/sandbox"
import { FSUtil } from "@yukioshi/core/fs-util"
import { Truncate } from "@/tool/truncate"
import { Image } from "@/image/image"
import { decodeDataUrl } from "@/util/data-url"
import { Process } from "@/util/process"
import { Cause, Effect, Exit, Fiber, Latch, Layer, Option, Scope, Context, Schema, Types } from "effect"
import { InstanceState } from "@/effect/instance-state"
import { TaskTool, type TaskPromptOps } from "@/tool/task"
import { SessionRunState } from "./run-state"
import { RuntimeFlags } from "@/effect/runtime-flags"
import { EventV2Bridge } from "@/event-v2-bridge"
import { Database } from "@yukioshi/core/database/database"
import { ModelV2 } from "@yukioshi/core/model"
import { ProviderV2 } from "@yukioshi/core/provider"
import { eq } from "drizzle-orm"
import { SessionTable } from "@yukioshi/core/session/sql"
import { SessionReminders } from "./reminders"
import { SessionTools } from "./tools"
import { LLMEvent } from "@yukioshi/llm"
import { Budget } from "@/budget"
import { Checkpoint } from "@/checkpoint"

// @ts-ignore global needed to suppress ai-sdk warning spam to stdout
globalThis.AI_SDK_LOG_WARNINGS = false

const decodeMessageInfo = Schema.decodeUnknownExit(SessionV1.Info)
const decodeMessagePart = Schema.decodeUnknownExit(SessionV1.Part)
const MAX_MCP_RESOURCE_BLOB_BYTES = 10 * 1024 * 1024
const SUPPORTED_MCP_RESOURCE_ATTACHMENT_MIMES = new Set([
  "application/pdf",
  "image/gif",
  "image/jpeg",
  "image/png",
  "image/webp",
])

const STRUCTURED_OUTPUT_DESCRIPTION = `Use this tool to return your final response in the requested structured format.

IMPORTANT:
- You MUST call this tool exactly once at the end of your response
- The input must be valid JSON matching the required schema
- Complete all necessary research and tool calls BEFORE calling this tool
- This tool provides your final answer - no further actions are taken after calling it`

const STRUCTURED_OUTPUT_SYSTEM_PROMPT = `IMPORTANT: The user has requested structured output. You MUST use the StructuredOutput tool to provide your final response. Do NOT respond with plain text - you MUST call the StructuredOutput tool with your answer formatted according to the schema.`

function mcpResourceBase64Size(value: string) {
  const trimmed = value.replace(/\s/g, "")
  const padding = trimmed.endsWith("==") ? 2 : trimmed.endsWith("=") ? 1 : 0
  return Math.max(0, Math.floor((trimmed.length * 3) / 4) - padding)
}

function formatMcpResourceBytes(value: number) {
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${Math.ceil(value / 1024)} KB`
  return `${Math.ceil(value / (1024 * 1024))} MB`
}

function createdAfter(a: SessionV1.User, b: SessionV1.User) {
  if (a.time.created !== b.time.created) return a.time.created > b.time.created
  return a.id > b.id
}

function isOrphanedInterruptedTool(part: SessionV1.ToolPart) {
  // cleanup() marks abandoned tool_use blocks this way after retries/aborts.
  // They are not pending work and must not trigger an assistant-prefill request.
  return part.state.status === "error" && part.state.metadata?.interrupted === true
}

type RedactOptions = NonNullable<Parameters<typeof Redact.maskDeep>[1]>

// Tool-call arguments (assistant) and tool results (tool role) are model/tool authored and reach the
// provider verbatim, so they get the same masking as user text. Stored data is not changed.
function maskToolTraffic<M extends { role: string; content: unknown }>(msg: M, options: RedactOptions | undefined): M {
  if (options?.enabled === false) return msg
  if (!Array.isArray(msg.content)) return msg
  if (msg.role !== "assistant" && msg.role !== "tool") return msg
  const content = msg.content.map((part: any) => {
    if (part?.type === "tool-call") return { ...part, input: Redact.maskDeep(part.input, options) }
    if (part?.type !== "tool-result") return part
    const output = part.output
    if (output?.type === "content" && Array.isArray(output.value)) {
      return {
        ...part,
        output: {
          ...output,
          value: output.value.map((item: any) =>
            item?.type === "text" && typeof item.text === "string"
              ? { ...item, text: Redact.maskDeep(item.text, options) }
              : item,
          ),
        },
      }
    }
    if (output && (output.type === "text" || output.type === "error-text" || output.type === "json" || output.type === "error-json"))
      return { ...part, output: { ...output, value: Redact.maskDeep(output.value, options) } }
    return part
  })
  return { ...msg, content }
}

export interface Interface {
  readonly cancel: (sessionID: SessionID) => Effect.Effect<void>
  readonly prompt: (input: PromptInput) => Effect.Effect<SessionV1.WithParts, Image.Error>
  readonly loop: (input: LoopInput) => Effect.Effect<SessionV1.WithParts>
  readonly shell: (input: ShellInput) => Effect.Effect<SessionV1.WithParts, Session.BusyError>
  readonly command: (input: CommandInput) => Effect.Effect<SessionV1.WithParts, Image.Error>
  readonly resolvePromptParts: (
    template: string,
    options?: { readonly restrictToProject?: boolean },
  ) => Effect.Effect<PromptInput["parts"]>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/SessionPrompt") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const status = yield* SessionStatus.Service
    const sessions = yield* Session.Service
    const agents = yield* Agent.Service
    const provider = yield* Provider.Service
    const processor = yield* SessionProcessor.Service
    const compaction = yield* SessionCompaction.Service
    const plugin = yield* Plugin.Service
    const commands = yield* Command.Service
    const config = yield* Config.Service
    const permission = yield* Permission.Service
    const fsys = yield* FSUtil.Service
    const mcp = yield* MCP.Service
    const lsp = yield* LSP.Service
    const registry = yield* ToolRegistry.Service
    const hooks = yield* Hooks.Service
    const truncate = yield* Truncate.Service
    const image = yield* Image.Service
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const scope = yield* Scope.Scope
    const instruction = yield* Instruction.Service
    const state = yield* SessionRunState.Service
    const revert = yield* SessionRevert.Service
    const summary = yield* SessionSummary.Service
    const sys = yield* SystemPrompt.Service
    const llm = yield* LLM.Service
    const events = yield* EventV2Bridge.Service
    const flags = yield* RuntimeFlags.Service
    const database = yield* Database.Service
    const budget = yield* Budget.Service
    const checkpoints = yield* Checkpoint.Service
    const { db } = database
    const ops = Effect.fn("SessionPrompt.ops")(function* () {
      return {
        cancel: (sessionID: SessionID) => cancel(sessionID),
        // Task prompts are authored by the model: never attach files outside the project.
        resolvePromptParts: (template: string) => resolvePromptParts(template, { restrictToProject: true }),
        prompt: (input: PromptInput) => prompt(input).pipe(Effect.catch(Effect.die)),
      } satisfies TaskPromptOps
    })

    const cancel = Effect.fn("SessionPrompt.cancel")(function* (sessionID: SessionID) {
      yield* Effect.logInfo("cancel", { "session.id": sessionID })
      yield* state.cancel(sessionID)
    })

    const resolvePromptParts = Effect.fn("SessionPrompt.resolvePromptParts")(function* (
      template: string,
      options?: { readonly restrictToProject?: boolean },
    ) {
      const ctx = yield* InstanceState.context
      const parts: Types.DeepMutable<PromptInput["parts"]> = [{ type: "text", text: template }]
      const files = ConfigMarkdown.files(template)
      const seen = new Set<string>()
      yield* Effect.forEach(
        files,
        Effect.fnUntraced(function* (match) {
          const name = match[1]
          if (!name) return
          if (seen.has(name)) return
          seen.add(name)

          const filepath = name.startsWith("~/")
            ? path.join(os.homedir(), name.slice(2))
            : path.resolve(options?.restrictToProject && ctx.worktree === "/" ? ctx.directory : ctx.worktree, name)

          const info = yield* fsys.stat(filepath).pipe(Effect.option)
          if (Option.isSome(info) && options?.restrictToProject) {
            // Compare real paths so symlinks and ~/ or absolute references cannot escape the project.
            const real = yield* fsys.resolve(filepath)
            const roots = [ctx.directory, ...(ctx.worktree === "/" ? [] : [ctx.worktree])]
            const inside = yield* Effect.forEach(roots, (root) => fsys.resolve(root)).pipe(
              Effect.map((resolved) => resolved.some((root) => FSUtil.contains(root, real))),
            )
            if (!inside) return
          }
          if (Option.isNone(info)) {
            const found = yield* agents.get(name)
            if (found) parts.push({ type: "agent", name: found.name })
            return
          }
          const stat = info.value
          parts.push({
            type: "file",
            url: pathToFileURL(filepath).href,
            filename: name,
            mime: stat.type === "Directory" ? "application/x-directory" : "text/plain",
          })
        }),
        { concurrency: "unbounded", discard: true },
      )
      return parts
    })

    const title = Effect.fn("SessionPrompt.ensureTitle")(function* (input: {
      session: Session.Info
      history: SessionV1.WithParts[]
      providerID: ProviderV2.ID
      modelID: ModelV2.ID
    }) {
      if (input.session.parentID) return
      if (!Session.isDefaultTitle(input.session.title)) return

      const real = (m: SessionV1.WithParts) =>
        m.info.role === "user" && !m.parts.every((p) => "synthetic" in p && p.synthetic)
      const idx = input.history.findIndex(real)
      if (idx === -1) return
      if (input.history.filter(real).length !== 1) return

      const context = input.history.slice(0, idx + 1)
      const firstUser = context[idx]
      if (!firstUser || firstUser.info.role !== "user") return
      const firstInfo = firstUser.info

      const subtasks = firstUser.parts.filter((p): p is SessionV1.SubtaskPart => p.type === "subtask")
      const onlySubtasks = subtasks.length > 0 && firstUser.parts.every((p) => p.type === "subtask")

      const ag = yield* agents.get("title")
      if (!ag) return
      const mdl = ag.model
        ? yield* provider.getModel(ag.model.providerID, ag.model.modelID)
        : ((yield* provider.getSmallModel(input.providerID)) ??
          (yield* provider.getModel(input.providerID, input.modelID)))
      const msgs = onlySubtasks
        ? [{ role: "user" as const, content: subtasks.map((p) => p.prompt).join("\n") }]
        : yield* MessageV2.toModelMessagesEffect(context, mdl)
      const text = yield* llm
        .stream({
          agent: ag,
          user: firstInfo,
          system: [],
          small: true,
          tools: {},
          model: mdl,
          sessionID: input.session.id,
          retries: 2,
          messages: [{ role: "user", content: "Generate a title for this conversation:\n" }, ...msgs],
        })
        .pipe(
          Stream.filter(LLMEvent.is.textDelta),
          Stream.map((e) => e.text),
          Stream.mkString,
          Effect.orDie,
        )
      const cleaned = text
        .replace(/<think>[\s\S]*?<\/think>\s*/g, "")
        .split("\n")
        .map((line) => line.trim())
        .find((line) => line.length > 0)
      if (!cleaned) return
      const t = cleaned.length > 100 ? cleaned.substring(0, 97) + "..." : cleaned
      yield* sessions
        .setTitle({ sessionID: input.session.id, title: t })
        .pipe(Effect.catchCause((cause) => Effect.logError("failed to generate title", { error: Cause.squash(cause) })))
    })

    // Auto mode: picks the mode for a user message once. Later steps of the same message reuse the
    // mode its first reply ran in, so the choice survives restarts and never changes mid-task.
    const autoMode = Effect.fn("SessionPrompt.autoMode")(function* (input: {
      user: SessionV1.User
      msgs: SessionV1.WithParts[]
      sessionID: SessionID
    }) {
      const earlier = input.msgs.find(
        (msg) => msg.info.role === "assistant" && msg.info.parentID === input.user.id,
      )?.info
      if (earlier?.role === "assistant" && Mode.MODES.includes(earlier.agent as Mode.Mode)) return earlier.agent

      const text = (input.msgs.find((msg) => msg.info.id === input.user.id)?.parts ?? [])
        .flatMap((part) => (part.type === "text" && !part.synthetic ? [part.text] : []))
        .join("\n")
        .trim()
      if (!text) {
        // Messages YukiOshi adds itself (for example "continue" after auto-compaction) carry on in the
        // mode the conversation was last routed to, instead of dropping a running task into Build.
        const autoUsers = new Set(
          input.msgs.flatMap((msg) => (msg.info.role === "user" && msg.info.agent === Mode.AUTO ? [msg.info.id] : [])),
        )
        const previous = input.msgs.findLast(
          (msg) =>
            msg.info.role === "assistant" &&
            autoUsers.has(msg.info.parentID) &&
            Mode.MODES.includes(msg.info.agent as Mode.Mode),
        )?.info
        return previous?.role === "assistant" ? previous.agent : "build"
      }
      const asked = Mode.named(text)
      if (asked) return asked
      const fallback = Mode.guess(text)

      const router = yield* agents.get("mode-router")
      if (!router) return fallback
      const model =
        (yield* provider.getSmallModel(input.user.model.providerID)) ??
        (yield* provider
          .getModel(input.user.model.providerID, input.user.model.modelID)
          .pipe(Effect.catch(() => Effect.succeed(undefined))))
      if (!model) return fallback

      const answer = yield* llm
        .stream({
          agent: router,
          user: input.user,
          system: [],
          small: true,
          tools: {},
          model,
          sessionID: input.sessionID,
          retries: 0,
          messages: [{ role: "user", content: text.slice(0, 4000) }],
        })
        .pipe(
          Stream.filter(LLMEvent.is.textDelta),
          Stream.map((event) => event.text),
          Stream.mkString,
          Effect.timeout("8 seconds"),
          Effect.catchCause((cause) =>
            // Stopping the session must still stop it; any other failure falls back to keywords.
            Cause.hasInterrupts(cause)
              ? Effect.interrupt
              : Effect.logWarning("auto mode router failed; using keywords", { error: Cause.squash(cause) }).pipe(
                  Effect.as(""),
                ),
          ),
        )
      const mode = Mode.parse(answer) ?? fallback
      yield* Effect.logInfo("auto mode", { "session.id": input.sessionID, mode })
      return mode
    })

    const handleSubtask = Effect.fn("SessionPrompt.handleSubtask")(function* (input: {
      task: SessionV1.SubtaskPart
      model: Provider.Model
      lastUser: SessionV1.User
      sessionID: SessionID
      session: Session.Info
      msgs: SessionV1.WithParts[]
    }) {
      const { task, model, lastUser, sessionID, session, msgs } = input
      const ctx = yield* InstanceState.context
      const promptOps = yield* ops()
      const { task: taskTool } = yield* registry.named()
      const taskModel = task.model ? yield* getModel(task.model.providerID, task.model.modelID, sessionID) : model
      const assistantMessage: SessionV1.Assistant = yield* sessions.updateMessage({
        id: MessageID.ascending(),
        role: "assistant",
        parentID: lastUser.id,
        sessionID,
        mode: task.agent,
        agent: task.agent,
        variant: lastUser.model.variant,
        path: { cwd: ctx.directory, root: ctx.worktree },
        cost: 0,
        tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
        modelID: taskModel.id,
        providerID: taskModel.providerID,
        time: { created: Date.now() },
      })
      let part: SessionV1.ToolPart = yield* sessions.updatePart({
        id: PartID.ascending(),
        messageID: assistantMessage.id,
        sessionID: assistantMessage.sessionID,
        type: "tool",
        callID: ulid(),
        tool: TaskTool.id,
        state: {
          status: "running",
          input: {
            prompt: task.prompt,
            description: task.description,
            subagent_type: task.agent,
            command: task.command,
          },
          time: { start: Date.now() },
        },
      })
      const taskArgs = {
        prompt: task.prompt,
        description: task.description,
        subagent_type: task.agent,
        command: task.command,
      }
      yield* plugin.trigger(
        "tool.execute.before",
        { tool: TaskTool.id, sessionID, callID: part.id },
        { args: taskArgs },
      )

      const taskAgent = yield* agents.get(task.agent)
      if (!taskAgent) {
        const available = (yield* agents.list()).filter((a) => !a.hidden).map((a) => a.name)
        const hint = available.length ? ` Available agents: ${available.join(", ")}` : ""
        const error = new NamedError.Unknown({ message: `Agent not found: "${task.agent}".${hint}` })
        yield* events.publish(Session.Event.Error, { sessionID, error: error.toObject() })
        throw error
      }

      let error: Error | undefined
      const taskAbort = new AbortController()
      const result = yield* taskTool
        .execute(taskArgs, {
          agent: task.agent,
          messageID: assistantMessage.id,
          sessionID,
          abort: taskAbort.signal,
          callID: part.callID,
          extra: { bypassAgentCheck: true, promptOps },
          messages: msgs,
          metadata: (val: { title?: string; metadata?: Record<string, any> }) =>
            Effect.gen(function* () {
              part = yield* sessions.updatePart({
                ...part,
                type: "tool",
                state: { ...part.state, ...val },
              } satisfies SessionV1.ToolPart)
            }),
          ask: (req: any) =>
            permission
              .ask({
                ...req,
                sessionID,
                ruleset: Permission.merge(taskAgent.permission, session.permission ?? []),
              })
              .pipe(Effect.orDie),
        })
        .pipe(
          Effect.catchCause((cause) => {
            const defect = Cause.squash(cause)
            error = defect instanceof Error ? defect : new Error(String(defect))
            return Effect.logError("subtask execution failed", {
              error,
              agent: task.agent,
              description: task.description,
            })
          }),
          Effect.onInterrupt(() =>
            Effect.gen(function* () {
              taskAbort.abort()
              assistantMessage.finish = "tool-calls"
              assistantMessage.time.completed = Date.now()
              yield* sessions.updateMessage(assistantMessage)
              if (part.state.status === "running") {
                yield* sessions.updatePart({
                  ...part,
                  state: {
                    status: "error",
                    error: "Cancelled",
                    time: { start: part.state.time.start, end: Date.now() },
                    metadata: part.state.metadata,
                    input: part.state.input,
                  },
                } satisfies SessionV1.ToolPart)
              }
            }),
          ),
        )

      const attachments = result?.attachments?.map((attachment) => ({
        ...attachment,
        id: PartID.ascending(),
        sessionID,
        messageID: assistantMessage.id,
      }))

      yield* plugin.trigger(
        "tool.execute.after",
        { tool: TaskTool.id, sessionID, callID: part.id, args: taskArgs },
        result,
      )

      assistantMessage.finish = "tool-calls"
      assistantMessage.time.completed = Date.now()
      yield* sessions.updateMessage(assistantMessage)

      if (result && part.state.status === "running") {
        yield* sessions.updatePart({
          ...part,
          state: {
            status: "completed",
            input: part.state.input,
            title: result.title,
            metadata: result.metadata,
            output: result.output,
            attachments,
            time: { ...part.state.time, end: Date.now() },
          },
        } satisfies SessionV1.ToolPart)
      }

      if (!result) {
        yield* sessions.updatePart({
          ...part,
          state: {
            status: "error",
            error: error ? `Tool execution failed: ${error.message}` : "Tool execution failed",
            time: {
              start: part.state.status === "running" ? part.state.time.start : Date.now(),
              end: Date.now(),
            },
            metadata: part.state.status === "pending" ? undefined : part.state.metadata,
            input: part.state.input,
          },
        } satisfies SessionV1.ToolPart)
      }

      if (!task.command) return

      const summaryUserMsg: SessionV1.User = {
        id: MessageID.ascending(),
        sessionID,
        role: "user",
        time: { created: Date.now() },
        agent: lastUser.agent,
        model: lastUser.model,
      }
      yield* sessions.updateMessage(summaryUserMsg)
      yield* sessions.updatePart({
        id: PartID.ascending(),
        messageID: summaryUserMsg.id,
        sessionID,
        type: "text",
        text: "Summarize the task tool output above and continue with your task.",
        synthetic: true,
      } satisfies SessionV1.TextPart)
    })

    const shellImpl = Effect.fn("SessionPrompt.shellImpl")(function* (input: ShellInput, ready?: Latch.Latch) {
      return yield* Effect.uninterruptibleMask((restore) =>
        Effect.gen(function* () {
          const markReady = ready ? ready.open.pipe(Effect.asVoid) : Effect.void
          const { msg, part, cwd, ruleset } = yield* Effect.gen(function* () {
            const ctx = yield* InstanceState.context
            const session = yield* sessions.get(input.sessionID).pipe(Effect.orDie)
            if (session.revert) {
              yield* revert.cleanup(session)
            }
            const agent = yield* agents.get(input.agent)
            if (!agent) {
              const available = (yield* agents.list()).filter((a) => !a.hidden).map((a) => a.name)
              const hint = available.length ? ` Available agents: ${available.join(", ")}` : ""
              const error = new NamedError.Unknown({ message: `Agent not found: "${input.agent}".${hint}` })
              yield* events.publish(Session.Event.Error, { sessionID: input.sessionID, error: error.toObject() })
              throw error
            }
            const model = input.model ?? agent.model ?? (yield* currentModel(input.sessionID))
            const userMsg: SessionV1.User = {
              id: input.messageID ?? MessageID.ascending(),
              sessionID: input.sessionID,
              time: { created: Date.now() },
              role: "user",
              agent: input.agent,
              model: { providerID: model.providerID, modelID: model.modelID },
            }
            yield* sessions.updateMessage(userMsg)
            const userPart: SessionV1.Part = {
              type: "text",
              id: PartID.ascending(),
              messageID: userMsg.id,
              sessionID: input.sessionID,
              text: "The following tool was executed by the user",
              synthetic: true,
            }
            yield* sessions.updatePart(userPart)

            const msg: SessionV1.Assistant = {
              id: MessageID.ascending(),
              sessionID: input.sessionID,
              parentID: userMsg.id,
              mode: input.agent,
              agent: input.agent,
              cost: 0,
              path: { cwd: ctx.directory, root: ctx.worktree },
              time: { created: Date.now() },
              role: "assistant",
              tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
              modelID: model.modelID,
              providerID: model.providerID,
            }
            yield* sessions.updateMessage(msg)
            const started = Date.now()
            const part: SessionV1.ToolPart = {
              type: "tool",
              id: PartID.ascending(),
              messageID: msg.id,
              sessionID: input.sessionID,
              tool: ShellID.ToolID,
              callID: ulid(),
              state: {
                status: "running",
                time: { start: started },
                input: { command: input.command },
              },
            }
            yield* sessions.updatePart(part)
            return { msg, part, cwd: ctx.directory, ruleset: Permission.merge(agent.permission, session.permission ?? []) }
          }).pipe(Effect.ensuring(markReady))

          const cfg = yield* config.get()
          const sh = Shell.preferred(typeof cfg.shell === "string" ? cfg.shell : undefined)
          const args = Shell.args(sh, input.command, cwd)
          let output = ""
          let aborted = false
          let refused = false

          const finish = Effect.uninterruptible(
            Effect.gen(function* () {
              if (aborted) {
                output += "\n\n" + ["<metadata>", "User aborted the command", "</metadata>"].join("\n")
              }
              const completed = Date.now()
              if (!msg.time.completed) {
                msg.time.completed = completed
                yield* sessions.updateMessage(msg)
              }
              if (part.state.status === "running" && refused) {
                part.state = {
                  status: "error",
                  error: "The command did not run: permission was refused or rejected.",
                  time: { ...part.state.time, end: completed },
                  input: part.state.input,
                  metadata: { output },
                }
                yield* sessions.updatePart(part)
              } else if (part.state.status === "running") {
                part.state = {
                  status: "completed",
                  time: { ...part.state.time, end: completed },
                  input: part.state.input,
                  title: "",
                  metadata: { output },
                  output,
                }
                yield* sessions.updatePart(part)
              }
            }),
          )

          const spawnShell = (sandbox: Sandbox.Profile | undefined) =>
            Effect.gen(function* () {
              const shellEnv = yield* plugin.trigger(
                "shell.env",
                { cwd, sessionID: input.sessionID, callID: part.callID },
                { env: {} },
              )
              const env = { ...shellEnv.env, TERM: "dumb" }
              const local = ChildProcess.make(sh, args, {
                cwd,
                extendEnv: true,
                env,
                stdin: "ignore",
                forceKillAfter: "3 seconds",
              })
              const cmd = sandbox ? yield* Sandbox.prepareCommand(local, cwd, env) : local
              const handle = yield* spawner.spawn(cmd)
              yield* Stream.runForEach(Stream.decodeText(handle.all), (chunk) =>
                Effect.gen(function* () {
                  output += chunk
                  if (part.state.status === "running") {
                    part.state.metadata = { output }
                    yield* sessions.updatePart(part)
                  }
                }),
              )
              yield* handle.exitCode
            })

          const exit = yield* restore(
            Effect.gen(function* () {
              const instance = yield* InstanceState.context
              const allowed = yield* authorizeCommand(
                { command: input.command, cwd, shell: sh, instance },
                (request) =>
                  permission.ask({
                    ...request,
                    sessionID: input.sessionID,
                    tool: { messageID: msg.id, callID: part.callID },
                    ruleset,
                  }),
              ).pipe(
                Effect.as(true),
                Effect.catch(() => Effect.succeed(false)),
                Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
                Effect.provideService(FSUtil.Service, fsys),
              )
              if (!allowed) {
                refused = true
                return
              }
              const sandbox = cfg.sandbox?.enabled ? sandboxProfile(instance, cfg.sandbox) : undefined
              yield* Effect.scoped(sandbox ? Sandbox.run(sandbox, spawnShell(sandbox)) : spawnShell(undefined)).pipe(
                Effect.orDie,
              )
            }),
          ).pipe(Effect.exit)

          if (Exit.isFailure(exit) && Cause.hasInterrupts(exit.cause) && !Cause.hasDies(exit.cause)) {
            aborted = true
          }
          yield* finish

          if (refused) return { info: msg, parts: [part] }
          if (Exit.isFailure(exit) && !aborted && !Cause.hasInterruptsOnly(exit.cause)) {
            return yield* Effect.failCause(exit.cause)
          }

          return { info: msg, parts: [part] }
        }),
      )
    })

    const getModel = Effect.fn("SessionPrompt.getModel")(function* (
      providerID: ProviderV2.ID,
      modelID: ModelV2.ID,
      sessionID: SessionID,
    ) {
      const exit = yield* provider.getModel(providerID, modelID).pipe(Effect.exit)
      if (Exit.isSuccess(exit)) return exit.value
      const err = Cause.squash(exit.cause)
      if (Provider.ModelNotFoundError.isInstance(err)) {
        yield* events.publish(Session.Event.Error, {
          sessionID,
          error: new NamedError.Unknown({ message: err.message }).toObject(),
        })
      }
      return yield* Effect.die(err)
    })

    const currentModel = Effect.fnUntraced(function* (sessionID: SessionID) {
      const current = yield* db
        .select({ model: SessionTable.model })
        .from(SessionTable)
        .where(eq(SessionTable.id, sessionID))
        .get()
        .pipe(Effect.orDie)
      if (current?.model) {
        return {
          providerID: ProviderV2.ID.make(current.model.providerID),
          modelID: ModelV2.ID.make(current.model.id),
          ...(current.model.variant && current.model.variant !== "default" ? { variant: current.model.variant } : {}),
        }
      }
      const match = yield* sessions
        .findMessage(sessionID, (m) => m.info.role === "user" && !!m.info.model)
        .pipe(Effect.orDie)
      if (Option.isSome(match) && match.value.info.role === "user") return match.value.info.model
      return yield* provider.defaultModel().pipe(Effect.orDie)
    })

    const createUserMessage = Effect.fn("SessionPrompt.createUserMessage")(function* (input: PromptInput) {
      const agentName = input.agent
      const ag = agentName ? yield* agents.get(agentName) : yield* agents.defaultInfo()
      if (!ag) {
        const available = (yield* agents.list()).filter((a) => !a.hidden).map((a) => a.name)
        const hint = available.length ? ` Available agents: ${available.join(", ")}` : ""
        const error = new NamedError.Unknown({ message: `Agent not found: "${agentName}".${hint}` })
        yield* events.publish(Session.Event.Error, { sessionID: input.sessionID, error: error.toObject() })
        throw error
      }

      const model = input.model ?? ag.model ?? (yield* currentModel(input.sessionID))
      const same = ag.model && model.providerID === ag.model.providerID && model.modelID === ag.model.modelID
      const full =
        !input.variant && ag.variant && (same || !ag.model)
          ? yield* provider
              .getModel(model.providerID, model.modelID)
              .pipe(Effect.catchIf(Provider.ModelNotFoundError.isInstance, () => Effect.succeed(undefined)))
          : undefined
      const variant = input.variant ?? (ag.variant && full?.variants?.[ag.variant] ? ag.variant : undefined)

      const info: SessionV1.User = {
        id: input.messageID ?? MessageID.ascending(),
        role: "user",
        sessionID: input.sessionID,
        time: { created: Date.now() },
        tools: input.tools,
        agent: ag.name,
        model: {
          providerID: model.providerID,
          modelID: model.modelID,
          variant,
        },
        system: input.system,
        format: input.format,
      }

      const current = yield* sessions.get(input.sessionID).pipe(Effect.orDie)
      if (
        current.agent !== info.agent ||
        current.model?.providerID !== info.model.providerID ||
        current.model?.id !== info.model.modelID ||
        (current.model?.variant === "default" ? undefined : current.model?.variant) !== info.model.variant
      ) {
        yield* sessions.setAgentModel({
          sessionID: input.sessionID,
          agent: info.agent,
          model: {
            id: info.model.modelID,
            providerID: info.model.providerID,
            variant: info.model.variant ?? "default",
          },
          time: info.time.created,
        })
      }

      yield* Effect.addFinalizer(() => instruction.clear(info.id))

      type Draft<T> = T extends SessionV1.Part ? Omit<T, "id"> & { id?: string } : never
      const assign = (part: Draft<SessionV1.Part>): SessionV1.Part => ({
        ...part,
        id: part.id ? PartID.make(part.id) : PartID.ascending(),
      })

      const resolvePart: (part: PromptInput["parts"][number]) => Effect.Effect<Draft<SessionV1.Part>[]> = Effect.fn(
        "SessionPrompt.resolveUserPart",
      )(function* (part) {
        if (part.type === "file") {
          if (part.source?.type === "resource") {
            const { clientName, uri } = part.source
            yield* Effect.logInfo("mcp resource", { clientName, uri, mime: part.mime })
            const pieces: Draft<SessionV1.Part>[] = [
              {
                messageID: info.id,
                sessionID: input.sessionID,
                type: "text",
                synthetic: true,
                text: `Reading MCP resource: ${part.filename} (${uri})`,
              },
            ]
            const exit = yield* mcp.readResource(clientName, uri).pipe(Effect.exit)
            if (Exit.isSuccess(exit)) {
              const content = exit.value
              if (!content) throw new Error(`Resource not found: ${clientName}/${uri}`)
              const items = Array.isArray(content.contents) ? content.contents : [content.contents]
              for (const c of items) {
                if (!c || typeof c !== "object") continue
                if ("text" in c && typeof c.text === "string" && c.text) {
                  pieces.push({
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: c.text,
                  })
                } else if ("blob" in c && typeof c.blob === "string" && c.blob) {
                  const mime = "mimeType" in c && typeof c.mimeType === "string" ? c.mimeType : part.mime
                  const filename = "uri" in c && typeof c.uri === "string" ? c.uri : part.filename
                  const size = mcpResourceBase64Size(c.blob)
                  if (!SUPPORTED_MCP_RESOURCE_ATTACHMENT_MIMES.has(mime)) {
                    pieces.push({
                      messageID: info.id,
                      sessionID: input.sessionID,
                      type: "text",
                      synthetic: true,
                      text: `[Binary MCP resource omitted: ${filename ?? uri} (${mime}, ${formatMcpResourceBytes(size)}) is not a supported attachment type]`,
                    })
                    continue
                  }
                  if (size > MAX_MCP_RESOURCE_BLOB_BYTES) {
                    pieces.push({
                      messageID: info.id,
                      sessionID: input.sessionID,
                      type: "text",
                      synthetic: true,
                      text: `[Binary MCP resource omitted: ${filename ?? uri} (${mime}, ${formatMcpResourceBytes(size)}) exceeds ${formatMcpResourceBytes(MAX_MCP_RESOURCE_BLOB_BYTES)}]`,
                    })
                    continue
                  }
                  pieces.push({
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: `[Binary MCP resource attached: ${filename ?? uri} (${mime})]`,
                  })
                  pieces.push({
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "file",
                    mime,
                    filename,
                    url: `data:${mime};base64,${c.blob}`,
                  })
                }
              }
            } else {
              const error = Cause.squash(exit.cause)
              yield* Effect.logError("failed to read MCP resource", { error, clientName, uri })
              const message = error instanceof Error ? error.message : String(error)
              pieces.push({
                messageID: info.id,
                sessionID: input.sessionID,
                type: "text",
                synthetic: true,
                text: `Failed to read MCP resource ${part.filename}: ${message}`,
              })
            }
            return pieces
          }
          const url = new URL(part.url)
          switch (url.protocol) {
            case "data:":
              if (part.mime === "text/plain") {
                return [
                  {
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: `Called the Read tool with the following input: ${JSON.stringify({ filePath: part.filename })}`,
                  },
                  {
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: decodeDataUrl(part.url),
                  },
                  { ...part, messageID: info.id, sessionID: input.sessionID },
                ]
              }
              break
            case "file:": {
              yield* Effect.logInfo("file", { mime: part.mime })
              const filepath = fileURLToPath(part.url)
              const mime = (yield* fsys.isDir(filepath)) ? "application/x-directory" : part.mime

              const { read } = yield* registry.named()
              const execRead = (args: Parameters<typeof read.execute>[0], extra?: Tool.Context["extra"]) => {
                const controller = new AbortController()
                return read
                  .execute(args, {
                    sessionID: input.sessionID,
                    abort: controller.signal,
                    agent: input.agent!,
                    messageID: info.id,
                    extra: { bypassCwdCheck: true, ...extra },
                    messages: [],
                    metadata: () => Effect.void,
                    ask: () => Effect.void,
                  })
                  .pipe(Effect.onInterrupt(() => Effect.sync(() => controller.abort())))
              }

              if (mime === "text/plain") {
                let offset: number | undefined
                let limit: number | undefined
                const range = { start: url.searchParams.get("start"), end: url.searchParams.get("end") }
                if (range.start != null) {
                  const filePathURI = part.url.split("?")[0]
                  let start = parseInt(range.start)
                  let end = range.end ? parseInt(range.end) : undefined
                  if (start === end) {
                    const symbols = yield* lsp.documentSymbol(filePathURI).pipe(Effect.catch(() => Effect.succeed([])))
                    for (const symbol of symbols) {
                      let r: LSP.Range | undefined
                      if ("range" in symbol) r = symbol.range
                      else if ("location" in symbol) r = symbol.location.range
                      if (r?.start?.line && r?.start?.line === start) {
                        start = r.start.line
                        end = r?.end?.line ?? start
                        break
                      }
                    }
                  }
                  offset = Math.max(start, 1)
                  if (end) limit = end - (offset - 1)
                }
                const args = { filePath: filepath, offset, limit }
                const pieces: Draft<SessionV1.Part>[] = [
                  {
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: `Called the Read tool with the following input: ${JSON.stringify(args)}`,
                  },
                ]
                const exit = yield* provider.getModel(info.model.providerID, info.model.modelID).pipe(
                  Effect.flatMap((mdl) => execRead(args, { model: mdl })),
                  Effect.exit,
                )
                if (Exit.isSuccess(exit)) {
                  const result = exit.value
                  pieces.push({
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: result.output,
                  })
                  if (result.attachments?.length) {
                    pieces.push(
                      ...result.attachments.map((a) => ({
                        ...a,
                        synthetic: true,
                        filename: a.filename ?? part.filename,
                        messageID: info.id,
                        sessionID: input.sessionID,
                      })),
                    )
                  } else {
                    pieces.push({ ...part, mime, messageID: info.id, sessionID: input.sessionID })
                  }
                } else {
                  const error = Cause.squash(exit.cause)
                  yield* Effect.logError("failed to read file", { error, filepath })
                  const message = error instanceof Error ? error.message : String(error)
                  yield* events.publish(Session.Event.Error, {
                    sessionID: input.sessionID,
                    error: new NamedError.Unknown({ message }).toObject(),
                  })
                  pieces.push({
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: `Read tool failed to read ${filepath} with the following error: ${message}`,
                  })
                }
                return pieces
              }

              if (mime === "application/x-directory") {
                const args = { filePath: filepath }
                const exit = yield* execRead(args).pipe(Effect.exit)
                if (Exit.isFailure(exit)) {
                  const error = Cause.squash(exit.cause)
                  yield* Effect.logError("failed to read directory", { error, filepath })
                  const message = error instanceof Error ? error.message : String(error)
                  yield* events.publish(Session.Event.Error, {
                    sessionID: input.sessionID,
                    error: new NamedError.Unknown({ message }).toObject(),
                  })
                  return [
                    {
                      messageID: info.id,
                      sessionID: input.sessionID,
                      type: "text",
                      synthetic: true,
                      text: `Read tool failed to read ${filepath} with the following error: ${message}`,
                    },
                  ]
                }
                return [
                  {
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: `Called the Read tool with the following input: ${JSON.stringify(args)}`,
                  },
                  {
                    messageID: info.id,
                    sessionID: input.sessionID,
                    type: "text",
                    synthetic: true,
                    text: exit.value.output,
                  },
                  { ...part, mime, messageID: info.id, sessionID: input.sessionID },
                ]
              }

              return [
                {
                  messageID: info.id,
                  sessionID: input.sessionID,
                  type: "text",
                  synthetic: true,
                  text: `Called the Read tool with the following input: {"filePath":"${filepath}"}`,
                },
                {
                  id: part.id,
                  messageID: info.id,
                  sessionID: input.sessionID,
                  type: "file",
                  url:
                    `data:${mime};base64,` +
                    Buffer.from(yield* fsys.readFile(filepath).pipe(Effect.catch(Effect.die))).toString("base64"),
                  mime,
                  filename: part.filename!,
                  source: part.source,
                },
              ]
            }
          }
        }

        if (part.type === "agent") {
          const perm = Permission.evaluate("task", part.name, ag.permission)
          const hint = perm.action === "deny" ? " . Invoked by user; guaranteed to exist." : ""
          return [
            { ...part, messageID: info.id, sessionID: input.sessionID },
            {
              messageID: info.id,
              sessionID: input.sessionID,
              type: "text",
              synthetic: true,
              text:
                " Use the above message and context to generate a prompt and call the task tool with subagent: " +
                part.name +
                hint,
            },
          ]
        }

        return [{ ...part, messageID: info.id, sessionID: input.sessionID }]
      })

      const resolvedParts = yield* Effect.forEach(input.parts, resolvePart, { concurrency: "unbounded" }).pipe(
        Effect.map((x) => x.flat().map(assign)),
      )

      yield* plugin.trigger(
        "chat.message",
        {
          sessionID: input.sessionID,
          agent: input.agent,
          model: input.model,
          messageID: input.messageID,
          variant: input.variant,
        },
        { message: info, parts: resolvedParts },
      )

      const parts = yield* Effect.forEach(resolvedParts, (part) =>
        part.type === "file" && part.mime.startsWith("image/")
          ? image.normalize(part).pipe(
              Effect.catchIf(
                (error) => error instanceof Image.ResizerUnavailableError,
                () => Effect.succeed(part),
              ),
            )
          : Effect.succeed(part),
      )

      const parsed = decodeMessageInfo(info, { errors: "all", propertyOrder: "original" })
      if (Exit.isFailure(parsed)) {
        yield* Effect.logError("invalid user message before save", {
          sessionID: input.sessionID,
          messageID: info.id,
          agent: info.agent,
          model: info.model,
          cause: Cause.pretty(parsed.cause),
        })
      }
      for (const [index, part] of parts.entries()) {
        const p = decodeMessagePart(part, { errors: "all", propertyOrder: "original" })
        if (Exit.isSuccess(p)) continue
        yield* Effect.logError("invalid user part before save", {
          sessionID: input.sessionID,
          messageID: info.id,
          partID: part.id,
          partType: part.type,
          index,
          cause: Cause.pretty(p.cause),
          part,
        })
      }

      yield* sessions.updateMessage(info)
      for (const part of parts) yield* sessions.updatePart(part)

      return { info, parts }
    }, Effect.scoped)

    const prompt: (input: PromptInput) => Effect.Effect<SessionV1.WithParts, Image.Error> = Effect.fn(
      "SessionPrompt.prompt",
    )(function* (input: PromptInput) {
      const session = yield* sessions.get(input.sessionID).pipe(Effect.orDie)
      yield* revert.cleanup(session)

      const ctx = yield* InstanceState.context
      const hooksCwd = ctx.worktree === "/" ? ctx.directory : ctx.worktree
      const cfg = yield* config.get()

      // "SessionStart" ~= first message in this session - avoids needing to hook every
      // Session.create() call site, several of which are internal (subagents, tasks) rather
      // than a user starting a new top-level conversation.
      const priorMessages = yield* sessions.messages({ sessionID: input.sessionID, limit: 1 }).pipe(Effect.orDie)
      const startContext: string[] = []
      if (priorMessages.length === 0) {
        const start = yield* hooks.run({
          hooks: cfg.hooks,
          event: "SessionStart",
          payload: { session_id: input.sessionID, source: "startup" },
          cwd: hooksCwd,
        })
        for (const warning of start.warnings) yield* Effect.logWarning("session start hook warning", { warning })
        startContext.push(...start.context)
        if (session.parentID) {
          // Task titles are "<description> (@<agent> subagent)"; the hook gets the two parts separately.
          const agentName = session.agent ?? input.agent ?? ""
          const suffix = ` (@${agentName} subagent)`
          const subStart = yield* hooks.run({
            hooks: cfg.hooks,
            event: "SubagentStart",
            payload: {
              session_id: input.sessionID,
              parent_session_id: session.parentID,
              agent_name: agentName,
              description: session.title.endsWith(suffix) ? session.title.slice(0, -suffix.length) : session.title,
            },
            cwd: hooksCwd,
          })
          for (const warning of subStart.warnings)
            yield* Effect.logWarning("subagent start hook warning", { warning })
        }
      }

      const promptText = input.parts
        .filter((p): p is SessionV1.TextPartInput => p.type === "text")
        .map((p) => p.text)
        .join("\n")
      const pre = yield* hooks.run({
        hooks: cfg.hooks,
        event: "UserPromptSubmit",
        payload: { session_id: input.sessionID, prompt: promptText },
        cwd: hooksCwd,
      })
      if (pre.blocked) {
        const error = new NamedError.Unknown({ message: pre.blocked })
        yield* events.publish(Session.Event.Error, { sessionID: input.sessionID, error: error.toObject() })
        throw error
      }
      const hookContext = [...startContext, ...pre.context]
      const finalInput: PromptInput =
        hookContext.length === 0
          ? input
          : {
              ...input,
              parts: [
                ...input.parts,
                ...hookContext.map((text) => ({ type: "text" as const, text, synthetic: true })),
              ],
            }

      const message = yield* createUserMessage(finalInput)
      yield* sessions.touch(input.sessionID)

      const permissions: PermissionV1.Rule[] = []
      for (const [t, enabled] of Object.entries(input.tools ?? {})) {
        permissions.push({ permission: t, action: enabled ? "allow" : "deny", pattern: "*" })
      }
      if (permissions.length > 0) {
        session.permission = permissions
        yield* sessions.setPermission({ sessionID: session.id, permission: permissions })
      }

      if (input.noReply === true) return message
      // A message sent while a turn runs is part of that turn's next model request (after the running tools
      // finish). If the turn was already ending when the message was saved, it never saw the message: start the
      // next turn for it. Cancelling forgets the message, so a cancelled turn does not restart on its own.
      yield* state.awaitReply(input.sessionID, message.info.id)
      return yield* Effect.gen(function* () {
        let result = yield* loop({ sessionID: input.sessionID })
        for (let attempt = 0; attempt < 2; attempt++) {
          if (!(yield* unansweredReplies(input.sessionID)).includes(message.info.id)) break
          result = yield* loop({ sessionID: input.sessionID })
        }
        return result
      }).pipe(Effect.ensuring(state.settleReply(input.sessionID, message.info.id)))
    })

    // Messages whose sender waits for a reply and that no model request has seen yet: no assistant message answers
    // them or a later user message.
    const unansweredReplies = Effect.fnUntraced(function* (sessionID: SessionID) {
      const waiting = yield* state.awaitingReply(sessionID)
      if (waiting.size === 0) return []
      const msgs = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
        Effect.provideService(Database.Service, database),
      )
      const users = new Map<string, SessionV1.User>()
      for (const msg of msgs) if (msg.info.role === "user") users.set(msg.info.id, msg.info)
      const answered = (user: SessionV1.User) =>
        msgs.some((msg) => {
          if (msg.info.role !== "assistant") return false
          if (msg.info.parentID === user.id) return true
          const parent = users.get(msg.info.parentID)
          return parent !== undefined && createdAfter(parent, user)
        })
      return [...waiting].filter((id) => {
        const user = users.get(id)
        return user !== undefined && !answered(user)
      })
    })

    const lastAssistant = Effect.fnUntraced(function* (sessionID: SessionID) {
      const match = yield* sessions.findMessage(sessionID, (m) => m.info.role !== "user").pipe(Effect.orDie)
      if (Option.isSome(match)) return match.value
      const msgs = yield* sessions.messages({ sessionID, limit: 1 }).pipe(Effect.orDie)
      if (msgs.length > 0) return msgs[0]
      throw new Error("Impossible")
    })

    const runLoopBody: (sessionID: SessionID) => Effect.Effect<SessionV1.WithParts> = Effect.fn("SessionPrompt.run")(
      function* (sessionID: SessionID) {
        const ctx = yield* InstanceState.context
        // The turn's checkpoint is diffed against the files as they are now, not against HEAD. Like the
        // end-of-turn checkpoint, this is a no-op outside git and must never stop the turn.
        yield* checkpoints.begin({ sessionID }).pipe(Effect.ignore)
        let structured: unknown
        let step = 0
        // Fallback models (fallback.enabled): once a provider fails a step, the rest of this run uses the
        // next configured model; every model tried is remembered so none is tried twice.
        let fallbackModel: Provider.Model | undefined
        const fallbackTried = new Set<string>()
        const switchToFallback = Effect.fnUntraced(function* (
          error: SessionV1.Assistant["error"],
          current: Provider.Model,
        ) {
          const cfg = yield* config.get()
          if (cfg.fallback?.enabled !== true || !SessionFallback.eligible(error)) return undefined
          fallbackTried.add(`${current.providerID}/${current.id}`)
          for (const candidate of SessionFallback.candidates(cfg.fallback.models, fallbackTried)) {
            fallbackTried.add(candidate)
            const parsed = Provider.parseModel(candidate)
            const next = yield* provider
              .getModel(parsed.providerID, parsed.modelID)
              .pipe(Effect.catch(() => Effect.succeed(undefined)))
            if (!next) continue
            yield* Effect.logInfo("switching to fallback model", {
              "session.id": sessionID,
              from: `${current.providerID}/${current.id}`,
              to: candidate,
            })
            const cooldown = cfg.fallback.cooldown ?? SessionFallback.DEFAULT_COOLDOWN_S
            yield* Effect.promise(() =>
              SessionFallback.rest(`${current.providerID}/${current.id}`, candidate, cooldown).catch(() => undefined),
            )
            return next
          }
          return undefined
        })
        // A model that failed over recently is still resting: start this run on the model that took over.
        let restChecked = false
        const restingStart = Effect.fnUntraced(function* (model: { providerID: string; modelID: string }) {
          const cfg = yield* config.get()
          if (cfg.fallback?.enabled !== true) return undefined
          const name = `${model.providerID}/${model.modelID}`
          const target = yield* Effect.promise(() => SessionFallback.restingTarget(name).catch(() => undefined))
          if (!target) return undefined
          const parsed = Provider.parseModel(target)
          const next = yield* provider
            .getModel(parsed.providerID, parsed.modelID)
            .pipe(Effect.catch(() => Effect.succeed(undefined)))
          if (!next) return undefined
          fallbackTried.add(name)
          fallbackTried.add(target)
          yield* Effect.logInfo("starting on fallback model while the chosen model rests", {
            "session.id": sessionID,
            from: name,
            to: target,
          })
          return next
        })
        const session = yield* sessions.get(sessionID).pipe(Effect.orDie)

        // A turn whose process was killed (kill -9, power loss) leaves an assistant message that never completed
        // and tools still marked running. Close them as interrupted, unless another live process owns this turn.
        yield* Effect.gen(function* () {
          if (RunningTurns.live().some((marker) => marker.sessionID === sessionID && marker.pid !== process.pid)) return
          const all = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
            Effect.provideService(Database.Service, database),
          )
          for (const item of all) {
            if (item.info.role !== "assistant" || item.info.time.completed) continue
            const now = Date.now()
            for (const part of item.parts) {
              if (part.type !== "tool" || (part.state.status !== "running" && part.state.status !== "pending")) continue
              const metadata = "metadata" in part.state && isRecord(part.state.metadata) ? part.state.metadata : {}
              yield* sessions.updatePart({
                ...part,
                state: {
                  ...part.state,
                  status: "error",
                  error: "Tool execution was interrupted: the process running it ended unexpectedly",
                  metadata: { ...metadata, interrupted: true },
                  time: { start: "time" in part.state ? part.state.time.start : now, end: now },
                },
              })
            }
            item.info.error ??= MessageV2.fromError(new DOMException("Aborted", "AbortError"), {
              providerID: item.info.providerID,
              aborted: true,
            })
            item.info.time.completed = now
            yield* sessions.updateMessage(item.info)
          }
        }).pipe(Effect.ignore)

        while (true) {
          yield* status.set(sessionID, { type: "busy" })
          yield* Effect.logInfo("loop", { "session.id": sessionID, step })

          let msgs = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
            Effect.provideService(Database.Service, database),
          )

          const { user: lastUser, assistant: lastAssistant, finished: lastFinished, tasks } = MessageV2.latest(msgs)

          if (!lastUser) throw new Error("No user message found in stream. This should never happen.")

          const lastAssistantMsg = msgs.findLast(
            (msg) => msg.info.role === "assistant" && msg.info.id === lastAssistant?.id,
          )
          // Some providers return "stop" even when the assistant message contains
          // tool calls. Keep the loop running so tool results can be sent back to
          // the model, but ignore cleanup-marked interrupted orphans.
          const hasToolCalls =
            lastAssistantMsg?.parts.some(
              (part) => part.type === "tool" && !part.metadata?.providerExecuted && !isOrphanedInterruptedTool(part),
            ) ?? false

          if (
            lastAssistant?.finish &&
            !["tool-calls", "unknown"].includes(lastAssistant.finish) &&
            !hasToolCalls &&
            lastAssistant.parentID === lastUser.id
          ) {
            const orphan = lastAssistantMsg?.parts.find(
              (part): part is SessionV1.ToolPart => part.type === "tool" && isOrphanedInterruptedTool(part),
            )
            if (orphan) {
              yield* Effect.logWarning("loop exit with orphaned interrupted tool", {
                "session.id": sessionID,
                messageID: lastAssistant.id,
                tool: orphan.tool,
                callID: orphan.callID,
              })
            }
            yield* Effect.logInfo("exiting loop", { "session.id": sessionID })
            break
          }

          step++
          if (step === 1)
            yield* title({
              session,
              modelID: lastUser.model.modelID,
              providerID: lastUser.model.providerID,
              history: msgs,
            }).pipe(Effect.ignore, Effect.forkIn(scope))

          if (!fallbackModel && !restChecked) {
            restChecked = true
            fallbackModel = yield* restingStart(lastUser.model)
          }
          const model = fallbackModel ?? (yield* getModel(lastUser.model.providerID, lastUser.model.modelID, sessionID))
          const budgetDecision = yield* budget.check(sessionID)
          if (!budgetDecision.allowed) {
            const error = new SessionV1.APIError({
              message: budgetDecision.exceeded!,
              isRetryable: false,
              metadata: { reason: "budget" },
            }).toObject()
            const blocked: SessionV1.Assistant = {
              id: MessageID.ascending(),
              parentID: lastUser.id,
              role: "assistant",
              mode: lastUser.agent,
              agent: lastUser.agent,
              variant: lastUser.model.variant,
              path: { cwd: ctx.directory, root: ctx.worktree },
              cost: 0,
              tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
              modelID: model.id,
              providerID: model.providerID,
              time: { created: Date.now(), completed: Date.now() },
              sessionID,
              error,
            }
            yield* sessions.updateMessage(blocked)
            yield* events.publish(Session.Event.Error, { sessionID, error })
            return { info: blocked, parts: [] }
          }
          if (budgetDecision.warning) {
            yield* events.publish(TuiEvent.ToastShow, {
              title: "Spending limit",
              message: budgetDecision.warning,
              variant: "warning",
              duration: 8000,
            })
          }
          const task = tasks.pop()

          if (task?.type === "subtask") {
            yield* handleSubtask({ task, model, lastUser, sessionID, session, msgs })
            continue
          }

          if (task?.type === "compaction") {
            const compactCfg = yield* config.get()
            const compacting = yield* hooks.run({
              hooks: compactCfg.hooks,
              event: "PreCompact",
              payload: { session_id: sessionID, trigger: task.auto ? "auto" : "manual" },
              cwd: ctx.worktree === "/" ? ctx.directory : ctx.worktree,
            })
            for (const warning of compacting.warnings) yield* Effect.logWarning("preCompact hook warning", { warning })
            const result = yield* compaction.process({
              messages: msgs,
              parentID: lastUser.id,
              sessionID,
              auto: task.auto,
              overflow: task.overflow,
            })
            if (result === "stop") break
            continue
          }

          if (
            lastFinished &&
            lastFinished.summary !== true &&
            (yield* compaction.isOverflow({ tokens: lastFinished.tokens, model }))
          ) {
            yield* compaction.create({ sessionID, agent: lastUser.agent, model: lastUser.model, auto: true })
            continue
          }

          const agentName =
            lastUser.agent === Mode.AUTO ? yield* autoMode({ user: lastUser, msgs, sessionID }) : lastUser.agent
          const agent = yield* agents.get(agentName)
          if (!agent) {
            const available = (yield* agents.list()).filter((a) => !a.hidden).map((a) => a.name)
            const hint = available.length ? ` Available agents: ${available.join(", ")}` : ""
            const error = new NamedError.Unknown({ message: `Agent not found: "${lastUser.agent}".${hint}` })
            yield* events.publish(Session.Event.Error, { sessionID, error: error.toObject() })
            throw error
          }
          const maxSteps = agent.steps ?? Infinity
          const isLastStep = step >= maxSteps
          msgs = yield* SessionReminders.apply({ messages: msgs, agent, session }).pipe(
            Effect.provideService(RuntimeFlags.Service, flags),
            Effect.provideService(FSUtil.Service, fsys),
            Effect.provideService(Session.Service, sessions),
          )
          {
            const cfg = yield* config.get()
            const user = msgs.findLast((m) => m.info.role === "user")
            const text =
              user
                ? SessionLearning.nudge({
                    sessionID,
                    messages: msgs,
                    enabled: cfg.learning?.nudges,
                    tools: Boolean(cfg.memory?.enabled || LearnedSkills.settings(cfg.skills?.learn).enabled),
                    minToolCalls: cfg.learning?.min_tool_calls,
                    everyTurns: cfg.learning?.every_turns,
                  })
                : undefined
            if (user && text)
              user.parts.push({
                id: PartID.ascending(),
                messageID: user.info.id,
                sessionID: user.info.sessionID,
                type: "text",
                text,
                synthetic: true,
              })
          }

          const msg: SessionV1.Assistant = {
            id: MessageID.ascending(),
            parentID: lastUser.id,
            role: "assistant",
            mode: agent.name,
            agent: agent.name,
            variant: lastUser.model.variant,
            path: { cwd: ctx.directory, root: ctx.worktree },
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            modelID: model.id,
            providerID: model.providerID,
            time: { created: Date.now() },
            sessionID,
          }
          yield* sessions.updateMessage(msg)

          const finalizeInterruptedAssistant = Effect.gen(function* () {
            if (msg.time.completed) return
            msg.error ??= MessageV2.fromError(new DOMException("Aborted", "AbortError"), {
              providerID: msg.providerID,
              aborted: true,
            })
            msg.time.completed = Date.now()
            yield* sessions.updateMessage(msg)
          })

          const handle = yield* processor
            .create({
              assistantMessage: msg,
              sessionID,
              model,
            })
            .pipe(Effect.onInterrupt(() => finalizeInterruptedAssistant))

          const outcome: "break" | "continue" = yield* Effect.gen(function* () {
            const lastUserMsg = msgs.findLast((m) => m.info.role === "user")
            const bypassAgentCheck = lastUserMsg?.parts.some((p) => p.type === "agent") ?? false
            const promptOps = yield* ops()

            const tools = yield* SessionTools.resolve({
              agent,
              session,
              model,
              processor: handle,
              bypassAgentCheck,
              messages: msgs,
              promptOps,
            }).pipe(
              Effect.provideService(Plugin.Service, plugin),
              Effect.provideService(Permission.Service, permission),
              Effect.provideService(ToolRegistry.Service, registry),
              Effect.provideService(MCP.Service, mcp),
              Effect.provideService(Truncate.Service, truncate),
              Effect.provideService(RuntimeFlags.Service, flags),
              Effect.provideService(Hooks.Service, hooks),
              Effect.provideService(Config.Service, config),
            )

            if (lastUser.format?.type === "json_schema") {
              tools["StructuredOutput"] = createStructuredOutputTool({
                schema: lastUser.format.schema,
                onSuccess(output) {
                  structured = output
                },
              })
            }

            if (step === 1)
              yield* summary.summarize({ sessionID, messageID: lastUser.id }).pipe(Effect.ignore, Effect.forkIn(scope))

            yield* plugin.trigger("experimental.chat.messages.transform", {}, { messages: msgs })

            const [skills, preloaded, env, instructions, mcpInstructions, memory, agentMemory, rawModelMsgs] = yield* Effect.all([
              sys.skills(agent),
              sys.preloadedSkills(agent),
              sys.environment(model),
              instruction.system().pipe(Effect.orDie),
              sys.mcp(agent, session.permission),
              sys.memory(),
              sys.agentMemory(agent),
              MessageV2.toModelMessagesEffect(msgs, model),
            ])
            const fullCfg = yield* config.get()
            const redactCfg = fullCfg.redact
            const repoMap = SessionRepoMap.systemText(ctx.worktree === "/" ? ctx.directory : ctx.worktree, fullCfg.repo_map)
            let promptRedacted = false
            const modelMsgs = rawModelMsgs.map((rawMsg) => {
              const msg = maskToolTraffic(rawMsg, redactCfg)
              if (msg.role !== "user") return msg
              if (typeof msg.content === "string") {
                const report = Redact.maskWithReport(msg.content, redactCfg)
                if (report.masked) {
                  promptRedacted = true
                  return { ...msg, content: report.text }
                }
                return msg
              }
              if (Array.isArray(msg.content)) {
                let changed = false
                const newContent = msg.content.map((part) => {
                  if (part.type === "text" && typeof part.text === "string") {
                    const report = Redact.maskWithReport(part.text, redactCfg)
                    if (report.masked) {
                      changed = true
                      promptRedacted = true
                      return { ...part, text: report.text }
                    }
                  }
                  return part
                })
                return changed ? { ...msg, content: newContent } : msg
              }
              return msg
            })
            if (promptRedacted) {
              yield* events.publish(TuiEvent.ToastShow, {
                title: "Redacted",
                message: "Secrets in prompt were masked before sending to the model",
                variant: "warning",
                duration: 6000,
              })
            }
            const system = [
              ...env,
              ...instructions,
              ...(memory ? [memory] : []),
              ...(agentMemory ? [agentMemory] : []),
              ...(repoMap ? [repoMap] : []),
              ...(mcpInstructions ? [mcpInstructions] : []),
              ...(skills ? [skills] : []),
              ...(preloaded ? [preloaded] : []),
            ]
            const format = lastUser.format ?? { type: "text" as const }
            if (format.type === "json_schema") system.push(STRUCTURED_OUTPUT_SYSTEM_PROMPT)
            const result = yield* handle.process({
              user: lastUser,
              agent,
              permission: session.permission,
              sessionID,
              parentSessionID: session.parentID,
              system,
              messages: [
                ...modelMsgs,
                ...(isLastStep ? [{ role: "assistant" as const, content: MAX_STEPS_PROMPT }] : []),
              ],
              tools,
              model,
              toolChoice: format.type === "json_schema" ? "required" : undefined,
            })

            if (structured !== undefined) {
              handle.message.structured = structured
              handle.message.finish = handle.message.finish ?? "stop"
              yield* sessions.updateMessage(handle.message)
              return "break" as const
            }

            const finished = handle.message.finish && !["tool-calls", "unknown"].includes(handle.message.finish)
            if (finished && !handle.message.error) {
              // Surface any content-filter finish (e.g. Anthropic stop_reason:
              // refusal) as an error. These turns may have produced no visible
              // output at all — previously the session went idle silently — or
              // partial text that was cut off by the provider's filter.
              if (handle.message.finish === "content-filter") {
                handle.message.error = new SessionV1.ContentFilterError({
                  message: "The response was blocked by the provider's content filter",
                }).toObject()
                yield* sessions.updateMessage(handle.message)
                yield* events.publish(Session.Event.Error, { sessionID, error: handle.message.error })
                return "break" as const
              }
              const currentMsgs = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
                Effect.provideService(Database.Service, database),
              )
              const currentMsg = currentMsgs.find((m) => m.info.id === handle.message.id)
              const hasContent =
                currentMsg &&
                currentMsg.parts.some(
                  (p) =>
                    p.type === "tool" ||
                    (p.type === "reasoning" && p.text.trim().length > 0) ||
                    (p.type === "text" && p.text.trim().length > 0),
                )
              if (!hasContent) {
                handle.message.error = new SessionV1.APIError({
                  message: "The provider returned an empty response with no content",
                  isRetryable: false,
                  metadata: {
                    url: model.api.url,
                    provider: model.providerID,
                  },
                }).toObject()
                yield* sessions.updateMessage(handle.message)
                yield* events.publish(Session.Event.Error, { sessionID, error: handle.message.error })
                return "break" as const
              }
              if (format.type === "json_schema") {
                handle.message.error = new SessionV1.StructuredOutputError({
                  message: "Model did not produce structured output",
                  retries: 0,
                }).toObject()
                yield* sessions.updateMessage(handle.message)
                return "break" as const
              }
            }

            if (result === "stop") {
              const next = yield* switchToFallback(handle.message.error, model)
              if (!next) return "break" as const
              fallbackModel = next
              return "continue" as const
            }
            if (result === "compact") {
              yield* compaction.create({
                sessionID,
                agent: lastUser.agent,
                model: lastUser.model,
                auto: true,
                overflow: !handle.message.finish,
              })
            }
            return "continue" as const
          }).pipe(
            Effect.ensuring(instruction.clear(handle.message.id)),
            Effect.onInterrupt(() => finalizeInterruptedAssistant),
          )
          if (outcome === "break") break
          continue
        }

        yield* compaction.prune({ sessionID }).pipe(Effect.ignore, Effect.forkIn(scope))

        // Fire-and-report only for now: main's "agent continues with the reason as a new
        // instruction (at most 3 times)" semantics for a blocked Stop hook are not implemented -
        // documented as a gap rather than risking a subtle infinite-loop bug in this function.
        const stopCwd = ctx.worktree === "/" ? ctx.directory : ctx.worktree
        const stopCfg = yield* config.get()
        // A subagent finishing is SubagentStop, as in Claude Code; Stop is for the session the person started.
        const stopping = yield* sessions.get(sessionID).pipe(Effect.orDie)
        const stopUser = (yield* MessageV2.filterCompactedEffect(sessionID).pipe(Effect.provideService(Database.Service, database))).findLast(
          (message) => message.info.role === "user",
        )
        const stopAgentName = stopping.agent ?? (stopUser?.info.role === "user" ? stopUser.info.agent : undefined)
        const stopAgent = stopAgentName ? yield* agents.get(stopAgentName) : undefined
        const stopResult = yield* hooks.run({
          hooks: Hooks.withAgent(stopCfg.hooks, stopAgent?.hooks, Boolean(stopping.parentID)),
          event: stopping.parentID ? "SubagentStop" : "Stop",
          payload: stopping.parentID
            ? { session_id: sessionID, parent_session_id: stopping.parentID }
            : { session_id: sessionID },
          cwd: stopCwd,
        })
        for (const warning of stopResult.warnings) yield* Effect.logWarning("stop hook warning", { warning })

        const finalMessages = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
          Effect.provideService(Database.Service, database),
        )
        const finalUser = finalMessages.findLast((message) => message.info.role === "user")
        const promptText = finalUser?.parts
          .flatMap((part) => (part.type === "text" && !part.synthetic ? [part.text] : []))
          .join(" ") ?? "YukiOshi checkpoint"
        yield* checkpoints.create({ sessionID, prompt: promptText }).pipe(Effect.ignore)

        return yield* lastAssistant(sessionID)
      },
    )

    // An agent's inline MCP servers live as long as the run that started them.
    const runLoop = (sessionID: SessionID) => runLoopBody(sessionID).pipe(Effect.ensuring(mcp.detach(sessionID)))

    // ---- Standing goals (/goal) ------------------------------------------------------------------------

    const pauseGoal = (sessionID: SessionID, note: string, paused: SessionGoal.PauseReason) =>
      Effect.promise(async () => {
        const goal = await SessionGoal.get(sessionID)
        if (goal?.status === "active") await SessionGoal.update(sessionID, { status: "paused", note, paused })
      })

    // Asks a small model whether the goal is met, from the goal and the end of the latest turn.
    const judgeGoal = Effect.fn("SessionPrompt.judgeGoal")(function* (input: {
      sessionID: SessionID
      goal: SessionGoal.Goal
      user: SessionV1.User
    }) {
      const msgs = yield* MessageV2.filterCompactedEffect(input.sessionID).pipe(
        Effect.provideService(Database.Service, database),
      )
      const turn = msgs.filter((msg) => msg.info.role === "assistant" && msg.info.parentID === input.user.id)
      const reply = turn
        .flatMap((msg) => msg.parts.flatMap((part) => (part.type === "text" && !part.synthetic ? [part.text] : [])))
        .join("\n")
        .trim()
      const tools = turn
        .flatMap((msg) =>
          msg.parts.flatMap((part) => (part.type === "tool" ? [`- ${part.tool}: ${part.state.status}`] : [])),
        )
        .slice(-40)
        .join("\n")

      const judge = yield* agents.get("goal-judge")
      if (!judge) return { verdict: "blocked", reason: "The goal check is not available." } as SessionGoal.Verdict
      const model =
        (yield* provider.getSmallModel(input.user.model.providerID)) ??
        (yield* provider
          .getModel(input.user.model.providerID, input.user.model.modelID)
          .pipe(Effect.catch(() => Effect.succeed(undefined))))
      if (!model) return { verdict: "blocked", reason: "No model is available to check the goal." } as SessionGoal.Verdict

      const answer = yield* llm
        .stream({
          agent: judge,
          user: input.user,
          system: [],
          small: true,
          tools: {},
          model,
          sessionID: input.sessionID,
          retries: 1,
          messages: [{ role: "user", content: SessionGoal.judgeInput(input.goal, reply, tools) }],
        })
        .pipe(
          Stream.filter(LLMEvent.is.textDelta),
          Stream.map((event) => event.text),
          Stream.mkString,
          Effect.timeout("45 seconds"),
          Effect.catchCause((cause) =>
            Cause.hasInterrupts(cause)
              ? Effect.interrupt
              : Effect.logWarning("goal check failed", { error: Cause.squash(cause) }).pipe(Effect.as("")),
          ),
        )
      return answer ? SessionGoal.parseVerdict(answer) : ({ verdict: "blocked", reason: "The goal check failed." } as const)
    })

    // Review mode (`yukioshi run --mode review`): a small model decides each action that is not low-risk. The
    // reviewer's agent and prompt are fixed here rather than looked up by name, so no config can replace them.
    const reviewerAgent: Agent.Info = {
      name: "permission-reviewer",
      mode: "primary",
      native: true,
      hidden: true,
      temperature: 0,
      permission: [{ permission: "*", pattern: "*", action: "deny" }],
      prompt: PermissionReview.PROMPT,
      options: {},
    }
    const undecided = (reason: string): PermissionReview.Verdict => ({ verdict: "ask", reason })

    const reviewPermission = Effect.fn("SessionPrompt.reviewPermission")(function* (request: PermissionV1.Request) {
      // Judge against what the person asked for in the top session, not a task an agent wrote for a subagent.
      let session = yield* sessions.get(request.sessionID)
      while (session.parentID) session = yield* sessions.get(session.parentID)
      const msgs = yield* MessageV2.filterCompactedEffect(session.id).pipe(
        Effect.provideService(Database.Service, database),
      )
      const users = msgs.filter((msg) => msg.info.role === "user")
      const user = users.at(-1)?.info
      if (user?.role !== "user") return undecided("There is no request to compare the action with.")
      const asked =
        users
          .map((msg) =>
            msg.parts
              .flatMap((part) => (part.type === "text" && !part.synthetic ? [part.text] : []))
              .join("\n")
              .trim(),
          )
          .filter(Boolean)
          .at(-1) ?? ""
      const model =
        (yield* provider.getSmallModel(user.model.providerID)) ??
        (yield* provider
          .getModel(user.model.providerID, user.model.modelID)
          .pipe(Effect.catch(() => Effect.succeed(undefined))))
      if (!model) return undecided("No model is available for the review.")
      const long = PermissionReview.tooLong(request)
      if (long) return long

      const answer = yield* llm
        .stream({
          agent: reviewerAgent,
          user,
          system: [],
          small: true,
          tools: {},
          model,
          sessionID: request.sessionID,
          retries: 1,
          messages: [{ role: "user", content: PermissionReview.input(request, asked) }],
        })
        .pipe(
          Stream.filter(LLMEvent.is.textDelta),
          Stream.map((event) => event.text),
          Stream.mkString,
          Effect.timeout("45 seconds"),
        )
      return PermissionReview.parse(answer)
    })
    yield* permission.setReviewer((request) =>
      reviewPermission(request).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterrupts(cause)
            ? Effect.interrupt
            : Effect.logWarning("permission review failed", { error: Cause.squash(cause) }).pipe(
                Effect.as(undecided("The review failed.")),
              ),
        ),
      ),
    )

    // Runs the loop, then keeps going while a goal is active and the judge says it is not met yet.
    const runWithGoal = (sessionID: SessionID): Effect.Effect<SessionV1.WithParts> =>
      Effect.gen(function* () {
        let result = yield* runLoop(sessionID)
        if ((yield* config.get()).goal?.enabled === false) return result
        while (true) {
          const goal = yield* Effect.promise(() => SessionGoal.get(sessionID))
          if (!goal || goal.status !== "active") return result
          const info = result.info
          if (info.role !== "assistant") return result
          if (info.error) {
            yield* pauseGoal(sessionID, "The last turn ended with an error.", "error")
            return result
          }
          const refused = result.parts.some(
            (part) => part.type === "tool" && part.state.status === "error" && /reject|denied/i.test(part.state.error),
          )
          if (refused) {
            yield* pauseGoal(sessionID, "A permission was refused or denied.", "refused")
            return result
          }
          if (goal.rounds >= goal.maxRounds) {
            yield* pauseGoal(sessionID, SessionGoal.roundLimitNote(goal), "rounds")
            return result
          }

          const msgs = yield* MessageV2.filterCompactedEffect(sessionID).pipe(
            Effect.provideService(Database.Service, database),
          )
          const user = MessageV2.latest(msgs).user
          if (!user) return result
          const verdict = yield* judgeGoal({ sessionID, goal, user })
          if (verdict.verdict === "done") {
            yield* Effect.promise(() => SessionGoal.update(sessionID, { status: "done", note: verdict.reason }))
            return result
          }
          if (verdict.verdict === "blocked") {
            yield* pauseGoal(sessionID, verdict.reason, "blocked")
            return result
          }

          yield* Effect.promise(() => SessionGoal.update(sessionID, { rounds: goal.rounds + 1, note: verdict.reason }))
          yield* createUserMessage({
            sessionID,
            agent: user.agent,
            model: user.model,
            variant: user.model.variant,
            parts: [{ type: "text", text: SessionGoal.continuation(goal, verdict.reason) }],
          }).pipe(Effect.orDie)
          result = yield* runLoop(sessionID)
        }
      }).pipe(Effect.onInterrupt(() => pauseGoal(sessionID, "You interrupted it.", "interrupted")))

    // Writes "/goal …" and YukiOshi's reply into the session without a model call.
    const goalReply = Effect.fn("SessionPrompt.goalReply")(function* (input: CommandInput, text: string) {
      const ctx = yield* InstanceState.context
      const model = input.model ? Provider.parseModel(input.model) : yield* currentModel(input.sessionID)
      const agentName = input.agent ?? (yield* agents.defaultAgent())
      const now = Date.now()
      const user: SessionV1.User = {
        id: MessageID.ascending(),
        sessionID: input.sessionID,
        time: { created: now },
        role: "user",
        agent: agentName,
        model: { providerID: model.providerID, modelID: model.modelID },
      }
      yield* sessions.updateMessage(user)
      yield* sessions.updatePart({
        id: PartID.ascending(),
        messageID: user.id,
        sessionID: input.sessionID,
        type: "text",
        text: `/${input.command} ${input.arguments}`.trim(),
      })
      const reply: SessionV1.Assistant = {
        id: MessageID.ascending(),
        sessionID: input.sessionID,
        parentID: user.id,
        mode: agentName,
        agent: agentName,
        cost: 0,
        path: { cwd: ctx.directory, root: ctx.worktree },
        time: { created: now, completed: now },
        role: "assistant",
        tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
        modelID: model.modelID,
        providerID: model.providerID,
        finish: "stop",
      }
      yield* sessions.updateMessage(reply)
      const part = yield* sessions.updatePart({
        id: PartID.ascending(),
        messageID: reply.id,
        sessionID: input.sessionID,
        type: "text",
        text,
        time: { start: now, end: now },
      })
      // No model ran, so nothing else reports the session as idle; clients such as `run` wait for it.
      yield* status.set(input.sessionID, { type: "idle" })
      return { info: reply, parts: [part] } satisfies SessionV1.WithParts
    })

    const learningCommand = Effect.fn("SessionPrompt.learningCommand")(function* (input: CommandInput) {
      const sub = input.arguments.trim().toLowerCase()
      if (sub === "on" || sub === "off") {
        yield* config.updateGlobal({ learning: { nudges: sub === "on" } })
        return yield* goalReply(input, `Learning nudges are ${sub}.`)
      }
      if (sub && sub !== "status") return yield* goalReply(input, "Usage: /learning on | off | status")
      const cfg = yield* config.get()
      return yield* goalReply(input, `Learning nudges are ${cfg.learning?.nudges ? "on" : "off"}.`)
    })

    const goalCommand = Effect.fn("SessionPrompt.goalCommand")(function* (input: CommandInput) {
      const cfg = yield* config.get()
      const sessionID = input.sessionID
      const args = input.arguments.trim()
      const sub = args.toLowerCase()
      if (cfg.goal?.enabled === false)
        return yield* goalReply(input, 'Goals are turned off ("goal": { "enabled": false } in yukioshi.json).')
      const current = yield* Effect.promise(() => SessionGoal.get(sessionID))

      if (!args || sub === "status") return yield* goalReply(input, SessionGoal.status(current))
      if (sub === "clear") {
        yield* Effect.promise(() => SessionGoal.clear(sessionID))
        return yield* goalReply(input, current ? "Goal cleared." : "There was no goal to clear.")
      }
      if (sub === "pause") {
        if (current?.status === "active")
          yield* Effect.promise(() => SessionGoal.update(sessionID, { status: "paused", note: "You paused it." }))
        return yield* goalReply(input, SessionGoal.status(yield* Effect.promise(() => SessionGoal.get(sessionID))))
      }

      const model = input.model ? Provider.parseModel(input.model) : undefined
      const parsed = SessionGoal.parseArgs(args)
      if ("error" in parsed) return yield* goalReply(input, parsed.error)
      const maxRounds = cfg.goal?.max_rounds ?? SessionGoal.DEFAULT_MAX_ROUNDS
      if (sub === "resume") {
        if (!current) return yield* goalReply(input, SessionGoal.status(undefined))
        if (current.status === "done") return yield* goalReply(input, SessionGoal.status(current))
        // A resumed goal gets a fresh allowance of rounds.
        const goal = yield* Effect.promise(() =>
          SessionGoal.set(sessionID, {
            ...current,
            status: "active",
            note: undefined,
            paused: undefined,
            maxRounds: current.rounds + (current.roundLimit ?? maxRounds),
          }),
        )
        return yield* prompt({
          sessionID,
          agent: input.agent,
          model,
          variant: input.variant,
          parts: [{ type: "text", text: SessionGoal.continuation(goal, "") }],
        })
      }

      const goalSet = {
        objective: parsed.objective,
        status: "active" as const,
        rounds: 0,
        maxRounds: parsed.maxRounds ?? maxRounds,
        roundLimit: parsed.maxRounds,
      }
      yield* Effect.promise(() => SessionGoal.set(sessionID, goalSet))
      return yield* prompt({
        sessionID,
        agent: input.agent,
        model,
        variant: input.variant,
        parts: [
          {
            type: "text",
            text: `Goal: ${parsed.objective}\n\nWork toward this goal until it is fully done and verified. Keep going step by step; ask me only if you are truly blocked.`,
          },
        ],
      })
    })

    // /loop (loop.enabled): one repeating prompt per session. A fiber in the layer's scope waits out the
    // interval and for the session to be idle, then runs the prompt or slash command again.
    const repeats = new Map<SessionID, { id: number; active: SessionRepeat.Active; fiber?: Fiber.Fiber<unknown, unknown> }>()
    const repeatNotes = new Map<SessionID, string>()
    let repeatIds = 0

    const runRepeat = (input: CommandInput, text: string): Effect.Effect<SessionV1.WithParts, Image.Error> => {
      if (!text.startsWith("/")) {
        const model = input.model ? Provider.parseModel(input.model) : undefined
        return prompt({
          sessionID: input.sessionID,
          agent: input.agent,
          model,
          variant: input.variant,
          parts: [{ type: "text", text }],
        })
      }
      const [name, ...rest] = text.slice(1).split(/\s+/)
      return command({ ...input, command: name!, arguments: rest.join(" ") })
    }

    /** Why a run means the loop should stop, or undefined when it went fine. */
    const repeatFailure = (result: SessionV1.WithParts) => {
      if (result.info.role !== "assistant" || !result.info.error) return undefined
      if (result.info.error.name === "MessageAbortedError") return "Stopped: you interrupted a run."
      const message = (result.info.error.data as { message?: unknown } | undefined)?.message
      return `Stopped: the last run failed${typeof message === "string" ? ` (${message})` : ""}.`
    }

    // A loop keeps spending tokens while nobody watches, so every run and every automatic stop shows a
    // toast in the terminal UI.
    const repeatToast = (message: string, variant: "info" | "warning") =>
      events.publish(TuiEvent.ToastShow, { title: "Loop", message, variant, duration: 6000 }).pipe(Effect.ignore)

    // Runs one loop iteration. In a self-paced loop the loop_wait tool is open during the run, and what the
    // agent asked for (a delay, or a stop) is applied to the loop afterwards. Returns a stop note, if any.
    const pacedRun = Effect.fnUntraced(function* (input: CommandInput, id: number) {
      const entry = repeats.get(input.sessionID)
      const selfPaced = entry?.id === id && entry.active.selfPaced === true
      const minS = (yield* config.get()).loop?.min_interval ?? SessionRepeat.DEFAULT_MIN_INTERVAL_S
      if (selfPaced) SessionRepeat.beginPaced(input.sessionID, minS)
      const text = entry?.active.prompt ?? ""
      const exit = yield* Effect.exit(
        runRepeat(
          input,
          selfPaced && !text.startsWith("/")
            ? `${text}\n\n(Self-paced loop: when this run is done, call loop_wait with seconds until the next run and a short reason, or stop: true if nothing more is needed.)`
            : text,
        ),
      )
      const wait = selfPaced ? SessionRepeat.endPaced(input.sessionID) : undefined
      const now = repeats.get(input.sessionID)
      let stopNote: string | undefined
      if (wait && now?.id === id) {
        if (wait.stop) stopNote = `Stopped: the agent ended the loop${wait.reason ? ` (${wait.reason})` : ""}.`
        else if (wait.seconds !== undefined) {
          repeats.set(input.sessionID, {
            ...now,
            active: { ...now.active, intervalMs: wait.seconds * 1000, reason: wait.reason },
          })
          yield* repeatToast(`Next run in ${SessionRepeat.duration(wait.seconds * 1000)}${wait.reason ? `: ${wait.reason}` : ""}`, "info")
        }
      } else if (selfPaced && now?.id === id) {
        repeats.set(input.sessionID, {
          ...now,
          active: { ...now.active, intervalMs: SessionRepeat.DEFAULT_INTERVAL_MS, reason: undefined },
        })
      }
      return { exit, stopNote }
    })

    const repeatLoop = (input: CommandInput, id: number): Effect.Effect<void> =>
      Effect.gen(function* () {
        const sessionID = input.sessionID
        while (true) {
          const current = repeats.get(sessionID)
          if (current?.id !== id) return
          if (current.active.runs >= current.active.maxRuns) {
            repeats.delete(sessionID)
            const note = `Stopped after ${current.active.runs} runs (loop.max_runs).`
            repeatNotes.set(sessionID, note)
            yield* repeatToast(note, "warning")
            return
          }
          const nextAt = Date.now() + current.active.intervalMs
          repeats.set(sessionID, { ...current, active: { ...current.active, nextAt } })
          yield* Effect.sleep(current.active.intervalMs)
          while ((yield* status.get(sessionID)).type !== "idle") yield* Effect.sleep("2 seconds")
          const before = repeats.get(sessionID)
          if (before?.id !== id) return
          const run = before.active.runs + 1
          repeats.set(sessionID, { ...before, active: { ...before.active, runs: run, nextAt: undefined } })
          yield* repeatToast(`Run ${run} of ${before.active.maxRuns}: ${before.active.prompt.slice(0, 80)} · /loop stop to end`, "info")
          const { exit, stopNote } = yield* pacedRun(input, id)
          const failure = Exit.isSuccess(exit) ? (repeatFailure(exit.value) ?? stopNote) : "Stopped: the last run could not start."
          if (failure && repeats.get(sessionID)?.id === id) {
            repeats.delete(sessionID)
            repeatNotes.set(sessionID, failure)
            yield* repeatToast(failure, "warning")
            return
          }
        }
      })

    const stopRepeat = Effect.fnUntraced(function* (sessionID: SessionID) {
      const current = repeats.get(sessionID)
      if (!current) return false
      repeats.delete(sessionID)
      if (current.fiber) yield* Fiber.interrupt(current.fiber)
      return true
    })

    const loopCommand: (input: CommandInput) => Effect.Effect<SessionV1.WithParts, Image.Error> = Effect.fn(
      "SessionPrompt.loopCommand",
    )(function* (input: CommandInput) {
      const cfg = yield* config.get()
      const sessionID = input.sessionID
      if (cfg.loop?.enabled === false)
        return yield* goalReply(input, '/loop is off. Turn it on by removing "loop": { "enabled": false } from yukioshi.json.')
      const parsed = SessionRepeat.parse(input.arguments, cfg.loop?.min_interval ?? SessionRepeat.DEFAULT_MIN_INTERVAL_S)
      if (parsed.kind === "invalid") return yield* goalReply(input, parsed.message)
      if (parsed.kind === "status")
        return yield* goalReply(input, SessionRepeat.status(repeats.get(sessionID)?.active, repeatNotes.get(sessionID)))
      if (parsed.kind === "stop") {
        const stopped = yield* stopRepeat(sessionID)
        repeatNotes.delete(sessionID)
        return yield* goalReply(input, stopped ? "Loop stopped." : "No loop is running.")
      }

      // A new loop replaces the old one. The first run happens now; the timer starts after it.
      yield* stopRepeat(sessionID)
      repeatNotes.delete(sessionID)
      const id = ++repeatIds
      const active: SessionRepeat.Active = {
        prompt: parsed.prompt,
        intervalMs: parsed.intervalMs,
        selfPaced: parsed.selfPaced,
        runs: 1,
        maxRuns: cfg.loop?.max_runs ?? SessionRepeat.DEFAULT_MAX_RUNS,
      }
      repeats.set(sessionID, { id, active })
      const first = yield* pacedRun(input, id)
      if (Exit.isFailure(first.exit)) {
        if (repeats.get(sessionID)?.id === id) repeats.delete(sessionID)
        return yield* Effect.failCause(first.exit.cause)
      }
      const result = first.exit.value
      const failure = repeatFailure(result) ?? first.stopNote
      if (failure) {
        if (repeats.get(sessionID)?.id === id) repeats.delete(sessionID)
        repeatNotes.set(sessionID, failure)
        return result
      }
      const current = repeats.get(sessionID)
      if (current?.id === id) {
        const fiber = yield* repeatLoop(input, id).pipe(Effect.ignore, Effect.forkIn(scope))
        repeats.set(sessionID, { ...repeats.get(sessionID)!, fiber })
      }
      return result
    })

    const loop: (input: LoopInput) => Effect.Effect<SessionV1.WithParts> = Effect.fn("SessionPrompt.loop")(function* (
      input: LoopInput,
    ) {
      return yield* state.ensureRunning(input.sessionID, lastAssistant(input.sessionID), runTurns(input.sessionID))
    })

    // Runs turns until no waiting message is left unanswered: a message saved while the last turn was ending (stop
    // hooks, checkpoint, goal check) starts the next turn here, so the session never goes idle in between.
    const runTurns = (sessionID: SessionID): Effect.Effect<SessionV1.WithParts> =>
      Effect.gen(function* () {
        let result = yield* runWithGoal(sessionID)
        const retried = new Set<MessageID>()
        while (true) {
          const waiting = (yield* unansweredReplies(sessionID)).filter((id) => !retried.has(id))
          if (waiting.length === 0) return result
          for (const id of waiting) retried.add(id)
          yield* Effect.logInfo("message arrived as the turn ended; starting the next turn", {
            "session.id": sessionID,
            messages: waiting,
          })
          result = yield* runWithGoal(sessionID)
        }
      })

    const shell: (input: ShellInput) => Effect.Effect<SessionV1.WithParts, Session.BusyError> = Effect.fn(
      "SessionPrompt.shell",
    )(function* (input: ShellInput) {
      const ready = yield* Latch.make()
      return yield* state.startShell(input.sessionID, lastAssistant(input.sessionID), shellImpl(input, ready), ready)
    })

    const command = Effect.fn("SessionPrompt.command")(function* (input: CommandInput) {
      yield* Effect.logInfo("command", {
        "session.id": input.sessionID,
        command: input.command,
        agent: input.agent,
      })
      if (input.command === "goal") return yield* goalCommand(input)
      if (input.command === "loop") return yield* loopCommand(input)
      if (input.command === "learning") return yield* learningCommand(input)
      const cmd = yield* commands.get(input.command)
      if (!cmd) {
        const available = (yield* commands.list()).map((c) => c.name)
        const hint = available.length ? ` Available commands: ${available.join(", ")}` : ""
        const error = new NamedError.Unknown({ message: `Command not found: "${input.command}".${hint}` })
        yield* events.publish(Session.Event.Error, { sessionID: input.sessionID, error: error.toObject() })
        throw error
      }
      const agentName = cmd.agent ?? input.agent

      const raw = input.arguments.match(argsRegex) ?? []
      const args = raw.map((arg) => arg.replace(quoteTrimRegex, ""))
      const rawTemplate = yield* Effect.promise(async () => cmd.template)
      // /undo must undo this session, not whichever session in the repository made the newest checkpoint.
      const templateCommand =
        cmd.name === Command.Default.UNDO ? rawTemplate.replaceAll("${sessionID}", input.sessionID) : rawTemplate

      const placeholders = templateCommand.match(placeholderRegex) ?? []
      let last = 0
      for (const item of placeholders) {
        const value = Number(item.slice(1))
        if (value > last) last = value
      }

      const withArgs = templateCommand.replaceAll(placeholderRegex, (_, index) => {
        const position = Number(index)
        const argIndex = position - 1
        if (argIndex >= args.length) return ""
        if (position === last) return args.slice(argIndex).join(" ")
        return args[argIndex]
      })
      const usesArgumentsPlaceholder = templateCommand.includes("$ARGUMENTS")
      let template = withArgs.replaceAll("$ARGUMENTS", input.arguments)

      if (placeholders.length === 0 && !usesArgumentsPlaceholder && input.arguments.trim()) {
        template = template + "\n\n" + input.arguments
      }

      const shellMatches = ConfigMarkdown.shell(template)
      if (shellMatches.length > 0) {
        const cfg = yield* config.get()
        const sh = Shell.preferred(typeof cfg.shell === "string" ? cfg.shell : undefined)
        const results = yield* Effect.promise(() =>
          Promise.all(
            shellMatches.map(async ([, cmd]) => (await Process.text([cmd], { shell: sh, nothrow: true })).text),
          ),
        )
        let index = 0
        template = template.replace(bashRegex, () => results[index++])
      }
      template = template.trim()

      const taskModel = yield* Effect.gen(function* () {
        if (cmd.model) return Provider.parseModel(cmd.model)
        if (cmd.agent) {
          const cmdAgent = yield* agents.get(cmd.agent)
          if (cmdAgent?.model) return cmdAgent.model
        }
        if (input.model) return Provider.parseModel(input.model)
        return yield* currentModel(input.sessionID)
      })

      yield* getModel(taskModel.providerID, taskModel.modelID, input.sessionID)

      const agent = agentName ? yield* agents.get(agentName) : yield* agents.defaultInfo()
      if (!agent) {
        const available = (yield* agents.list()).filter((a) => !a.hidden).map((a) => a.name)
        const hint = available.length ? ` Available agents: ${available.join(", ")}` : ""
        const error = new NamedError.Unknown({ message: `Agent not found: "${agentName}".${hint}` })
        yield* events.publish(Session.Event.Error, { sessionID: input.sessionID, error: error.toObject() })
        throw error
      }

      // MCP prompt templates come from a remote server, so they must not pull in files outside the
      // project. References the user typed in the command arguments stay unrestricted (explicit consent).
      const templateParts =
        cmd.source === "mcp"
          ? yield* Effect.gen(function* () {
              const restricted = yield* resolvePromptParts(template, { restrictToProject: true })
              const typed = (yield* resolvePromptParts(input.arguments)).slice(1)
              const key = (part: (typeof restricted)[number]) =>
                part.type === "file" ? `file:${part.url}` : part.type === "agent" ? `agent:${part.name}` : undefined
              const known = new Set(restricted.map(key))
              return [...restricted, ...typed.filter((part) => !known.has(key(part)))]
            })
          : yield* resolvePromptParts(template)
      const inputFiles = new Set(
        input.parts?.filter((part) => new URL(part.url).protocol === "file:").map((part) => fileURLToPath(part.url)),
      )
      const uniqueTemplateParts = templateParts.filter(
        (part) => part.type !== "file" || !inputFiles.has(fileURLToPath(part.url)),
      )
      const isSubtask = (agent.mode === "subagent" && cmd.subtask !== false) || cmd.subtask === true
      const parts = isSubtask
        ? [
            {
              type: "subtask" as const,
              agent: agent.name,
              description: cmd.description ?? "",
              command: input.command,
              model: { providerID: taskModel.providerID, modelID: taskModel.modelID },
              prompt: templateParts.find((y) => y.type === "text")?.text ?? "",
            },
          ]
        : [...uniqueTemplateParts, ...(input.parts ?? [])]

      const userAgent = isSubtask ? (input.agent ?? (yield* agents.defaultInfo()).name) : agent.name
      const userModel = isSubtask
        ? input.model
          ? Provider.parseModel(input.model)
          : yield* currentModel(input.sessionID)
        : taskModel

      yield* plugin.trigger(
        "command.execute.before",
        { command: input.command, sessionID: input.sessionID, arguments: input.arguments },
        { parts },
      )

      const result = yield* prompt({
        sessionID: input.sessionID,
        messageID: input.messageID,
        model: userModel,
        agent: userAgent,
        parts,
        variant: input.variant,
      })
      yield* events.publish(Command.Event.Executed, {
        name: input.command,
        sessionID: input.sessionID,
        arguments: input.arguments,
        messageID: result.info.id,
      })
      return result
    })

    return Service.of({
      cancel,
      prompt,
      loop,
      shell,
      command,
      resolvePromptParts,
    })
  }),
)

const ModelRef = Schema.Struct({
  providerID: ProviderV2.ID,
  modelID: ModelV2.ID,
})

export const PromptInput = Schema.Struct({
  sessionID: SessionID,
  messageID: Schema.optional(MessageID),
  model: Schema.optional(ModelRef),
  agent: Schema.optional(Schema.String),
  noReply: Schema.optional(Schema.Boolean),
  tools: Schema.optional(Schema.Record(Schema.String, Schema.Boolean)).annotate({
    description:
      "@deprecated tools and permissions have been merged, you can set permissions on the session itself now",
  }),
  format: Schema.optional(SessionV1.Format),
  system: Schema.optional(Schema.String),
  variant: Schema.optional(Schema.String),
  parts: Schema.Array(
    Schema.Union([
      SessionV1.TextPartInput,
      SessionV1.FilePartInput,
      SessionV1.AgentPartInput,
      SessionV1.SubtaskPartInput,
    ]).annotate({ discriminator: "type" }),
  ),
})
export type PromptInput = Schema.Schema.Type<typeof PromptInput>

export class LoopInput extends Schema.Class<LoopInput>("SessionPrompt.LoopInput")({
  sessionID: SessionID,
}) {}

export const ShellInput = Schema.Struct({
  sessionID: SessionID,
  messageID: Schema.optional(MessageID),
  agent: Schema.String,
  model: Schema.optional(ModelRef),
  command: Schema.String,
})
export type ShellInput = Schema.Schema.Type<typeof ShellInput>

export const CommandInput = Schema.Struct({
  messageID: Schema.optional(MessageID),
  sessionID: SessionID,
  agent: Schema.optional(Schema.String),
  model: Schema.optional(Schema.String),
  arguments: Schema.String,
  command: Schema.String,
  variant: Schema.optional(Schema.String),
  // Inlined (no identifier annotation) to keep the original SDK output — the
  // PromptInput call site below references FilePartInput by ref via the
  // Schema export in message-v2.ts.
  parts: Schema.optional(
    Schema.Array(
      Schema.Union([
        Schema.Struct({
          id: Schema.optional(PartID),
          type: Schema.Literal("file"),
          mime: Schema.String,
          filename: Schema.optional(Schema.String),
          url: Schema.String,
          source: Schema.optional(SessionV1.FilePartSource),
        }),
      ]).annotate({ discriminator: "type" }),
    ),
  ),
})
export type CommandInput = Schema.Schema.Type<typeof CommandInput>

/** @internal Exported for testing */
export function createStructuredOutputTool(input: {
  schema: Record<string, any>
  onSuccess: (output: unknown) => void
}): AITool {
  // Remove $schema property if present (not needed for tool input)
  const { $schema: _, ...toolSchema } = input.schema

  return tool({
    description: STRUCTURED_OUTPUT_DESCRIPTION,
    inputSchema: jsonSchema(toolSchema as JSONSchema7),
    async execute(args) {
      // AI SDK validates args against inputSchema before calling execute()
      input.onSuccess(args)
      return {
        output: "Structured output captured successfully.",
        title: "Structured Output",
        metadata: { valid: true },
      }
    },
    toModelOutput({ output }) {
      return {
        type: "text",
        value: output.output,
      }
    },
  })
}
const bashRegex = /!`([^`]+)`/g
// Match [Image N] as single token, quoted strings, or non-space sequences
const argsRegex = /(?:\[Image\s+\d+\]|"[^"]*"|'[^']*'|[^\s"']+)/gi
const placeholderRegex = /\$(\d+)/g
const quoteTrimRegex = /^["']|["']$/g

export const node = LayerNode.make({
  service: Service,
  layer: layer,
  deps: [
    SessionStatus.node,
    Budget.node,
    Checkpoint.node,
    Session.node,
    Agent.node,
    Provider.node,
    SessionProcessor.node,
    SessionCompaction.node,
    Plugin.node,
    Command.node,
    Config.node,
    Permission.node,
    FSUtil.node,
    MCP.node,
    LSP.node,
    ToolRegistry.node,
    Hooks.node,
    Truncate.node,
    Image.node,
    CrossSpawnSpawner.node,
    Instruction.node,
    SessionRunState.node,
    SessionRevert.node,
    SessionSummary.node,
    SystemPrompt.node,
    LLM.node,
    EventV2Bridge.node,
    RuntimeFlags.node,
    Database.node,
  ],
})

export * as SessionPrompt from "./prompt"
