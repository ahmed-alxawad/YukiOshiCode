export * as HooksPlugin from "./plugin.js"

import { define, type Context } from "@yukioshi/plugin/effect/plugin"
import type { Session } from "@yukioshi/schema/session"
import { TuiEvent } from "@yukioshi/schema/tui-event"
import { Tool } from "@yukioshi/schema/tool"
import { AppProcess } from "@yukioshi/util/process"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { Bus } from "../bus.js"
import { Config } from "../config.js"
import * as ShellSelect from "../shell/select.js"
import { ProjectTrust } from "../project/trust.js"
import { HookSources } from "./sources.js"
import { HooksRunner, type EventName, type HookSet } from "./runner.js"
import { Agent } from "../agent.js"

// An agent file's own hooks, by event, in the keys of its `hooks` field.
const AGENT_KEYS = { PreToolUse: "preToolUse", PostToolUse: "postToolUse", Stop: "stop" } as const
// A subagent's agent counts its "stop" hooks as SubagentStop, as the fork does.
const AGENT_CHILD_KEYS = { PreToolUse: "preToolUse", PostToolUse: "postToolUse", SubagentStop: "stop" } as const

/** The hooks of the fork's lifecycle, wired to the plugin hook points of this build. */
export const Plugin = define({
  id: "opencode.hooks",
  effect: (ctx: Context) =>
    Effect.gen(function* () {
      const config = yield* Config.Service
      const global = yield* Global.Service
      const processes = yield* AppProcess.Service
      const shell = yield* ShellSelect.Service
      const bus = yield* Bus.Service
      const directory = ctx.location.directory

      // Sessions whose first step already ran SessionStart (or SubagentStart); in-process, so a restart runs it again.
      const started = new Set<string>()
      // UserPromptSubmit output waiting for the next step of its session.
      const pending = new Map<string, string[]>()
      // Sessions whose last Stop hook blocked, so the next Stop is told so through stop_hook_active.
      const stopBlocked = new Set<string>()

      const hooksNow = Effect.gen(function* () {
        const entries = yield* config.entries()
        if (!HookSources.hasProjectHooks(entries, global.config))
          return HookSources.hookSet(entries, global.config, false)
        // Project hooks run a program or send data, so they need the project to be trusted (its config fingerprint).
        const trusted = yield* Effect.promise(async () => {
          const root = await ProjectTrust.resolveRoot(directory)
          return (await ProjectTrust.status(root, global.state)) === "trusted"
        }).pipe(Effect.orElseSucceed(() => false))
        return HookSources.hookSet(entries, global.config, trusted)
      })

      const agents = yield* Agent.Service

      // The agent's own hooks run after the global ones, in that agent's sessions only.
      const withAgent = (hooks: HookSet, agentID: Agent.ID | undefined, child = false) =>
        Effect.gen(function* () {
          if (agentID === undefined) return hooks
          const own = (yield* agents.get(agentID).pipe(Effect.orElseSucceed(() => undefined)))?.hooks
          if (own === undefined) return hooks
          const merged: { -readonly [Event in keyof HookSet]: HookSet[Event] } = { ...hooks }
          for (const [event, key] of Object.entries(child ? AGENT_CHILD_KEYS : AGENT_KEYS) as Array<[EventName, keyof typeof own]>) {
            const list = own[key]
            if (list?.length) merged[event] = [...(merged[event] ?? []), ...list]
          }
          return merged
        })

      const agentOf = (sessionID: Session.ID) =>
        ctx.session.get({ sessionID }).pipe(
          Effect.map((info) => info.agent),
          Effect.orElseSucceed(() => undefined),
        )

      const runEvent = (event: EventName, payload: Record<string, unknown>, toolName?: string, agentID?: Agent.ID) =>
        Effect.gen(function* () {
          const hooks = yield* withAgent(yield* hooksNow, agentID, event === "SubagentStop")
          const result = yield* HooksRunner.run({ hooks, event, payload, cwd: directory, toolName }).pipe(
            Effect.provideService(AppProcess.Service, processes),
            Effect.provideService(ShellSelect.Service, shell),
          )
          // A hook that failed and did not block is never silent: a line in the log and a notice for the user.
          for (const message of result.warnings) {
            yield* Effect.logWarning(message)
            yield* bus.publish(TuiEvent.ToastShow, { title: "Hooks", message, variant: "warning", duration: 8000 })
          }
          return result
        })

      // The parent session of a subagent, or undefined for a session the user started.
      const parentOf = (sessionID: Session.ID) =>
        ctx.session.get({ sessionID }).pipe(
          Effect.map((info) => info.parentID),
          Effect.orElseSucceed(() => undefined),
        )

      // Before a tool call. A block fails the call before it runs, and the reason goes to the model as the error.
      yield* ctx.tool.hook("execute.before", (event) =>
        Effect.gen(function* () {
          const result = yield* runEvent(
            "PreToolUse",
            {
              session_id: event.sessionID,
              tool_name: event.tool,
              tool_input: event.input,
              tool_use_id: event.id,
            },
            event.tool,
            event.agent,
          )
          if (result.blocked !== undefined) return yield* Effect.fail(new Tool.Error({ message: result.blocked }))
        }),
      )

      // After a tool call ran. A block cannot undo the call; its reason is added to the result as feedback.
      yield* ctx.tool.hook("execute.after", (event) =>
        Effect.gen(function* () {
          const result = yield* runEvent(
            "PostToolUse",
            {
              session_id: event.sessionID,
              tool_name: event.tool,
              tool_input: event.input,
              tool_use_id: event.id,
              status: event.status,
              tool_response:
                event.status === "completed"
                  ? { output: event.result.output, metadata: event.result.metadata }
                  : { error: event.error.message },
            },
            event.tool,
            event.agent,
          )
          if (event.status !== "completed") return
          if (result.blocked === undefined && result.replaced === undefined) return
          // A hook's updatedToolOutput replaces the text the model sees; a block adds its reason after it.
          const feedback =
            result.blocked === undefined ? [] : [{ type: "text" as const, text: `PostToolUse hook feedback: ${result.blocked}` }]
          const content =
            result.replaced !== undefined ? [{ type: "text" as const, text: result.replaced }] : event.result.content
          event.result = {
            ...event.result,
            content:
              typeof content === "string"
                ? [{ type: "text", text: content }, ...feedback]
                : [...(content ?? []), ...feedback],
          }
        }),
      )

      // Before the user's message is stored. A block refuses the message: it is neither stored nor sent, and the reason
      // is the error the caller gets. Context is kept for the next step of the session.
      yield* ctx.session.hook("prompt", (event) =>
        Effect.gen(function* () {
          const result = yield* runEvent("UserPromptSubmit", { session_id: event.sessionID, prompt: event.prompt.text })
          if (result.blocked !== undefined) {
            event.refused = result.blocked
            return
          }
          if (result.context.length > 0)
            pending.set(event.sessionID, [...(pending.get(event.sessionID) ?? []), ...result.context])
        }),
      )

      // Before each model step: SessionStart once per session, then the pending context, as messages for the model.
      yield* ctx.session.hook("experimental.step", (event) =>
        Effect.gen(function* () {
          const sessionID = event.sessionID
          const notes: string[] = []
          if (!started.has(sessionID)) {
            started.add(sessionID)
            const info = yield* ctx.session.get({ sessionID }).pipe(Effect.orElseSucceed(() => undefined))
            const parent = info?.parentID
            // Task titles are "<description> (@<agent> subagent)"; the hook gets the two parts separately.
            const suffix = ` (@${info?.agent ?? ""} subagent)`
            const result = yield* runEvent(
              parent === undefined ? "SessionStart" : "SubagentStart",
              parent === undefined
                ? { session_id: sessionID, source: "startup" }
                : {
                    session_id: sessionID,
                    parent_session_id: parent,
                    agent_name: info?.agent ?? "",
                    description: info?.title?.endsWith(suffix) ? info.title.slice(0, -suffix.length) : (info?.title ?? ""),
                  },
            )
            notes.push(...result.context)
          }
          notes.push(...(pending.get(sessionID) ?? []))
          pending.delete(sessionID)
          for (const text of notes) event.messages.push({ text, description: "Hook output" })
        }),
      )

      // When the session goes idle after its work: Stop, or SubagentStop for a child. A block continues the session.
      yield* ctx.session.hook("experimental.idle", (event) =>
        Effect.gen(function* () {
          const sessionID = event.sessionID
          const parent = yield* parentOf(sessionID)
          const child = parent !== undefined
          const repeated = stopBlocked.has(sessionID)
          const result = yield* runEvent(
            child ? "SubagentStop" : "Stop",
            child
              ? { session_id: sessionID, parent_session_id: parent, stop_hook_active: repeated }
              : { session_id: sessionID, stop_hook_active: repeated },
            undefined,
            yield* agentOf(sessionID),
          )
          if (result.blocked === undefined) {
            stopBlocked.delete(sessionID)
            return
          }
          // A hook that blocks again on its own continuation would loop forever, so the second block only warns.
          if (repeated) return
          stopBlocked.add(sessionID)
          yield* ctx.session
            .synthetic({
              sessionID,
              text: `A ${child ? "SubagentStop" : "Stop"} hook asked the session to continue: ${result.blocked}`,
              metadata: { source: "hook" },
            })
            .pipe(
              // The block was not delivered: say so, and let the next Stop enforce it again.
              Effect.catch((error) => {
                stopBlocked.delete(sessionID)
                return Effect.logWarning("Stop hook block could not be delivered", { sessionID, error })
              }),
            )
        }),
      )

      // Before a long conversation is compacted.
      yield* ctx.session.hook("compaction", (event) =>
        runEvent("PreCompact", { session_id: event.sessionID, trigger: event.trigger ?? "auto" }).pipe(Effect.asVoid),
      )

      // When the agent is about to ask the user for permission.
      yield* ctx.permission.hook("evaluate", (event) =>
        event.effect === "ask"
          ? runEvent("Notification", {
              session_id: event.sessionID,
              message: `Permission needed for ${event.action}: ${event.resources.join(", ")}`,
              tool_name: event.action,
              resources: event.resources,
            }, event.action).pipe(Effect.asVoid)
          : Effect.void,
      )
    }),
})
