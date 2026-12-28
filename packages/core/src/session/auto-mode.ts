export * as SessionAutoMode from "./auto-mode.js"

import { Cause, Duration, Effect } from "effect"
import * as Mode from "../agent/mode.js"
import type { SessionMessage } from "./message.js"

/** Longest message text the router reads; the mode is decided by its opening, not by a long paste. */
export const MAX_TEXT_LENGTH = 4000
/** The router is a convenience: a slow one must not hold the turn back. */
export const ROUTER_TIMEOUT = Duration.seconds(8)

export type Plan =
  /** The mode is known without asking the router: an earlier reply in this turn, or a continuation. */
  | { readonly _tag: "settled"; readonly mode: Mode.Mode }
  /** The router must choose; `key` identifies the user message so one message is routed once. */
  | { readonly _tag: "ask"; readonly key: string; readonly text: string }

const isMode = (agent: string): agent is Mode.Mode => (Mode.MODES as readonly string[]).includes(agent)

/**
 * Decides how an auto-mode turn starts from the stored messages. Later steps of the turn reuse the mode their first
 * reply ran in, so the mode never changes mid-task. A message with no text (for example "continue" after compaction)
 * carries on in the mode the conversation was last routed to, not in Build, unless auto mode was chosen since then.
 */
export function plan(messages: ReadonlyArray<SessionMessage.Info>): Plan {
  const latestIndex = messages.findLastIndex((message) => message.type === "user")
  if (latestIndex === -1) return { _tag: "settled", mode: "build" }
  const latest = messages[latestIndex]
  if (latest?.type !== "user") return { _tag: "settled", mode: "build" }

  for (let index = latestIndex + 1; index < messages.length; index++) {
    const message = messages[index]
    if (message?.type === "assistant" && isMode(message.agent)) return { _tag: "settled", mode: message.agent }
  }

  const text = latest.text.trim()
  if (!text) return { _tag: "settled", mode: lastRouted(messages) ?? "build" }
  return { _tag: "ask", key: latest.id, text: text.slice(0, MAX_TEXT_LENGTH) }
}

function lastRouted(messages: ReadonlyArray<SessionMessage.Info>): Mode.Mode | undefined {
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index]
    if (message?.type === "agent-switched" && message.agent === Mode.AUTO) return undefined
    if (message?.type === "assistant" && isMode(message.agent)) return message.agent
  }
  return undefined
}

/**
 * Chooses the mode for one message: a mode named in the text, else the router's answer, else keywords. Only an
 * interrupt escapes; a router that is slow, fails or answers nonsense falls back to keywords.
 */
export const choose = Effect.fn("SessionAutoMode.choose")(function* (input: {
  readonly text: string
  /** Asks the router model; it answers with a mode name. */
  readonly ask: (text: string) => Effect.Effect<string | undefined, unknown>
  readonly timeout?: Duration.Input
}) {
  const named = Mode.named(input.text)
  if (named) return named

  const answer = yield* input.ask(input.text).pipe(
    Effect.timeout(input.timeout ?? ROUTER_TIMEOUT),
    Effect.catchCause((cause) =>
      Cause.hasInterrupts(cause)
        ? Effect.interrupt
        : Effect.logWarning("auto mode router failed; using keywords", { error: Cause.squash(cause) }).pipe(
            Effect.as(undefined),
          ),
    ),
  )
  const mode = (answer === undefined ? undefined : Mode.parse(answer)) ?? Mode.guess(input.text)
  yield* Effect.logInfo("auto mode", { mode })
  return mode
})
