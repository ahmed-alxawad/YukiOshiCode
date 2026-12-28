// Learning nudges (learning.nudges, off by default): after a long turn or one that fixed an error, the next turn gets
// one hidden reminder that the agent may save a lesson with memory_save or skill_save. The reminder never saves
// anything and grants no permission; the agent decides and the usual prompts still apply.
export * as LearningPlugin from "./learning.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Effect, Stream } from "effect"
import { Config } from "../config.js"
import { Global } from "@yukioshi/util/global"
import { ConfigEntryObserver } from "../config/plugin/entry-observer.js"
import { LearningSettings } from "../learning/settings.js"
import { MemoryTools } from "../tool/plugin/memory.js"

export const REMINDER =
  "<system-reminder>The previous turn was long or fixed an error. If it taught something reusable, you may save it: " +
  "memory_save for a durable project fact or correction, skill_save for a repeatable procedure. Save only if it is " +
  "genuinely reusable and not specific to this one task; otherwise ignore this note. Saving still follows the normal " +
  "permission rules.</system-reminder>"

interface Turn {
  calls: number
  failed: boolean
  fixed: boolean
}

/** Whether a finished turn was long, or fixed an error. A failure followed by a success counts as fixed. */
export function qualifies(turn: Turn, minToolCalls: number) {
  return turn.calls >= minToolCalls || turn.fixed
}

export const Plugin = define({
  id: "yukioshi.learning",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const global = yield* Global.Service
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.command.reload(), (entries) =>
      LearningSettings.nudges(entries, global.config),
    )
    const configured = () => LearningSettings.nudges(loaded.entries, global.config)
    // Nudges point at memory_save and skill_save: with neither tool offered there is nothing to suggest.
    const settings = () => {
      const current = configured()
      const toolsOffered =
        MemoryTools.offered(loaded.entries) || LearningSettings.skills(loaded.entries, global.config).enabled
      return { ...current, enabled: current.enabled && toolsOffered }
    }

    const turns = new Map<string, Turn>()
    const count = (sessionID: string) => {
      const current = turns.get(sessionID) ?? { calls: 0, failed: false, fixed: false }
      turns.set(sessionID, current)
      return current
    }
    // Per session: the finished turns, the turn of the last nudge, and whether the next turn carries one.
    const finished = new Map<string, number>()
    const lastNudge = new Map<string, number>()
    const pending = new Map<string, boolean>()

    yield* ctx.event.subscribe({ types: ["session.tool.called", "session.tool.failed", "session.tool.success"] }).pipe(
      Stream.runForEach((event) =>
        Effect.sync(() => {
          const sessionID = event.data.sessionID as string
          const turn = count(sessionID)
          if (event.type === "session.tool.called") turn.calls++
          if (event.type === "session.tool.failed") turn.failed = true
          if (event.type === "session.tool.success" && turn.failed) turn.fixed = true
        }),
      ),
      Effect.forkScoped({ startImmediately: true }),
    )

    // A turn ends when the session goes idle. Its nudge, if any, is decided here and used by the next turn's steps.
    yield* ctx.session.hook("experimental.idle", (event) =>
      Effect.sync(() => {
        const sessionID = event.sessionID
        const current = settings()
        const turn = turns.get(sessionID) ?? { calls: 0, failed: false, fixed: false }
        turns.delete(sessionID)
        const done = (finished.get(sessionID) ?? 0) + 1
        finished.set(sessionID, done)
        const last = lastNudge.get(sessionID)
        const due = last === undefined || done - last >= current.everyTurns
        const nudge = current.enabled && due && qualifies(turn, current.minToolCalls)
        pending.set(sessionID, nudge)
        if (nudge) lastNudge.set(sessionID, done)
      }),
    )

    // Every step of the next turn carries the reminder, so it survives the steps of a long turn.
    yield* ctx.session.hook("experimental.step", (event) =>
      Effect.sync(() => {
        if (!pending.get(event.sessionID)) return
        event.messages.push({
          text: REMINDER,
          metadata: { source: "learning", reminder: true },
        })
      }),
    )

    yield* ctx.command.transform((editor) => {
      editor.add({
        name: "learning",
        description: "turn learning nudges on or off [on | off | status]",
        execute: (input) =>
          Effect.gen(function* () {
            const sub = input.prompt.text.trim().toLowerCase()
            if (sub === "on" || sub === "off") {
              if (!config.update) return yield* Effect.fail(new Error("This config cannot be changed from here."))
              yield* config.update({ learning: { nudges: sub === "on" } })
              return yield* Effect.fail(new Error(`Learning nudges are ${sub}.`))
            }
            if (sub !== "" && sub !== "status") return yield* Effect.fail(new Error("Usage: /learning on | off | status"))
            return yield* Effect.fail(new Error(`Learning nudges are ${configured().enabled ? "on" : "off"}.`))
          }),
      })
    })
  }),
})
