export * as SessionRunnerFallback from "./fallback.js"

import type { AIError } from "@yukioshi/ai/effect"
import { TuiEvent } from "@yukioshi/schema/tui-event"
import type { SessionError } from "@yukioshi/schema/session-error"
import { Effect } from "effect"
import type { Bus } from "../../bus.js"
import type { Config } from "../../config.js"
import { Model } from "../../model.js"
import { Provider } from "../../provider.js"
import type { SessionContext } from "../context.js"
import { SessionEvent } from "../event.js"
import { SessionFallback } from "../fallback.js"
import type { SessionSchema } from "../schema.js"
import type { SessionStore } from "../store.js"

interface Dependencies {
  readonly config: Config.Interface
  readonly models: Model.Interface
  readonly context: SessionContext.Interface
  readonly bus: Bus.Interface
  readonly store: SessionStore.Interface
}

const name = (ref: Model.Ref) => `${ref.providerID}/${ref.id}`

const parse = (reference: string) => {
  const slash = reference.indexOf("/")
  return Model.Ref.make({
    providerID: Provider.ID.make(reference.slice(0, slash)),
    id: Model.ID.make(reference.slice(slash + 1)),
  })
}

/**
 * The fallback models of one drain (`fallback.enabled`). Once a model failed, or while it rests, the drain stays on the
 * next model of `fallback.models`; the session's own model selection is never changed. With the setting off nothing
 * here reads or writes anything but the config.
 */
export const make = (deps: Dependencies, sessionID: SessionSchema.ID) => {
  const tried = new Set<string>()
  let stored: Model.Ref | undefined
  // The model the session had selected when we switched away from it: choosing another one ends the override.
  let override: { readonly chosen: Model.Ref | undefined; readonly to: Model.Ref } | undefined
  let restChecked = false

  const settings = deps.config.entries().pipe(Effect.map(SessionFallback.configured))

  const apply = (session: SessionSchema.Info): SessionSchema.Info => {
    stored = session.model
    if (!override) return session
    if (stored?.id !== override.chosen?.id || stored?.providerID !== override.chosen?.providerID) {
      override = undefined
      tried.clear()
      restChecked = false
      return session
    }
    return { ...session, model: override.to }
  }

  const warnings = (messages: readonly string[]) =>
    Effect.forEach(messages, (message) => Effect.logWarning(message), { discard: true })

  const tell = (message: string) =>
    deps.bus.publish(TuiEvent.ToastShow, { title: "Model fallback", message, variant: "warning", duration: 8000 })

  // A Session without a model of its own stays on the model its last step ran on, which would be the fallback for
  // good. So the model it was using is written down before another one takes a step.
  const keep = (selected: Pick<SessionContext.Selection, "session" | "agent">, current: Model.Ref) =>
    Effect.gen(function* () {
      if (stored || selected.agent.info.model) return
      if ((yield* deps.store.get(sessionID))?.model) return
      yield* deps.bus.publish(SessionEvent.ModelSelected, { sessionID, model: current })
      stored = current
    })

  const usable = (selected: Pick<SessionContext.Selection, "session" | "agent">, ref: Model.Ref) =>
    Effect.gen(function* () {
      const listed = (yield* deps.models.available()).some(
        (model) => model.providerID === ref.providerID && model.id === ref.id,
      )
      if (!listed) return false
      const resolved = yield* deps.context
        .resolveModel({ ...selected.session, model: ref }, { kind: "primary", agent: selected.agent.id })
        .pipe(Effect.option)
      return resolved._tag === "Some"
    })

  /** Moves a fresh drain off a model that failed over a short while ago. True when the selection changed. */
  const start = (selected: SessionContext.Selection) =>
    Effect.gen(function* () {
      if (restChecked) return false
      restChecked = true
      const fallback = yield* settings
      if (!fallback) return false
      const current = yield* deps.context
        .resolveModel(selected.session, { kind: "primary", agent: selected.agent.id })
        .pipe(Effect.option)
      if (current._tag === "None") return false
      const from = name(current.value.ref)
      const invalid: string[] = []
      const target = yield* Effect.promise(() =>
        SessionFallback.restingTarget(from, Date.now(), undefined, (message) => invalid.push(message)),
      )
      yield* warnings(invalid)
      // The rest file can be older than the list: a model that is no longer listed is never used.
      if (!target || !SessionFallback.candidates(fallback.models, new Set()).includes(target)) return false
      const ref = parse(target)
      if (!(yield* usable(selected, ref))) return false
      tried.add(from).add(target)
      yield* keep(selected, current.value.ref)
      override = { chosen: stored, to: ref }
      yield* Effect.logInfo("starting on fallback model while the chosen model rests", { sessionID, from, to: target })
      yield* tell(`${from} failed a short while ago; using ${target} for now.`)
      return true
    })

  /** Picks the model that takes over from `current` after a step it could not finish, when there is one. */
  const next = (input: {
    readonly selected: Pick<SessionContext.Selection, "session" | "agent">
    readonly current: Model.Ref
    readonly cause: AIError
    readonly error: SessionError.Error
  }) =>
    Effect.gen(function* () {
      const fallback = yield* settings
      if (!fallback || !SessionFallback.eligible(input.cause)) return undefined
      const from = name(input.current)
      tried.add(from)
      for (const candidate of SessionFallback.candidates(fallback.models, tried)) {
        tried.add(candidate)
        const ref = parse(candidate)
        if (!(yield* usable(input.selected, ref))) {
          yield* Effect.logWarning("fallback model is not available", { sessionID, model: candidate })
          continue
        }
        yield* keep(input.selected, input.current)
        override = { chosen: stored, to: ref }
        const invalid: string[] = []
        // The cooldown only saves later turns a failed attempt, so failing to record it must not stop this one.
        yield* Effect.tryPromise(() =>
          SessionFallback.rest(
            from,
            candidate,
            fallback.cooldown ?? SessionFallback.DEFAULT_COOLDOWN_S,
            Date.now(),
            undefined,
            (message) => invalid.push(message),
          ),
        ).pipe(Effect.catch((cause) => Effect.logWarning("could not record the fallback cooldown", { cause })))
        yield* warnings(invalid)
        yield* Effect.logInfo("switching to fallback model", { sessionID, from, to: candidate })
        yield* tell(`${from} failed: ${input.error.message}\nContinuing with ${candidate}.`)
        return candidate
      }
      return undefined
    })

  return { apply, settings, start, next }
}
