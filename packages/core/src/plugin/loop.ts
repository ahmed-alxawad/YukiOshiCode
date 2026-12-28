export * as LoopPlugin from "./loop.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { optional } from "@yukioshi/schema/schema"
import { Cause, Effect, FiberMap, Schema, Stream } from "effect"
import { Config } from "../config.js"
import { ConfigEntryObserver } from "../config/plugin/entry-observer.js"
import type { Session } from "../session.js"
import { SessionRepeat } from "../session/repeat.js"

/**
 * `/loop` runs a prompt again in its Session after each interval, once the Session is idle. Without an interval the
 * agent picks each delay with the loop_wait tool. A loop lives in this process only: it ends with `/loop stop`, after
 * `loop.max_runs` runs, when a run fails or is interrupted, or when the server stops.
 */

const SELF_PACED_NOTE =
  "(Self-paced loop: when this run is done, call loop_wait with seconds until the next run and a short reason, or stop: true if nothing more is needed.)"

export const WaitInput = Schema.Struct({
  seconds: Schema.Number.pipe(optional).annotate({
    description: "Seconds to wait before the next run (kept between loop.min_interval and 3600)",
  }),
  reason: Schema.String.check(Schema.isMaxLength(200))
    .pipe(optional)
    .annotate({ description: "Why this delay, in a few words; shown in the loop notice" }),
  stop: Schema.Boolean.pipe(optional).annotate({ description: "End the loop instead of waiting" }),
})

const WAIT_DESCRIPTION =
  "Only for a self-paced /loop run: say how long to wait before the next run, with a short reason, or stop the loop with stop: true when nothing more is needed. The delay is kept between the loop's minimum interval and one hour. Refused outside a self-paced loop."

/** The delay or stop the agent asked for during one self-paced run. */
interface Wait {
  readonly seconds?: number
  readonly stop?: boolean
  readonly reason?: string
}

interface Run extends SessionRepeat.Active {
  readonly id: number
}

export const Plugin = define({
  id: "opencode.loop",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    // loop.enabled is read from the observed config; a change swaps the command and the tool in or out.
    const loaded = yield* ConfigEntryObserver.observe(
      config,
      ctx.event,
      Effect.andThen(ctx.tool.reload(), ctx.command.reload()),
      (entries) => Config.latest(entries, "loop")?.enabled,
    )
    const settings = () => Config.latest(loaded.entries, "loop")
    const enabled = () => settings()?.enabled !== false
    const minS = () => settings()?.min_interval ?? SessionRepeat.DEFAULT_MIN_INTERVAL_S
    const maxRuns = () => settings()?.max_runs ?? SessionRepeat.DEFAULT_MAX_RUNS

    const loops = yield* FiberMap.make<Session.ID>()
    const active = new Map<Session.ID, Run>()
    const endings = new Map<Session.ID, string>()
    // Why the running loop's last run failed or was interrupted, set by the event feed and read after the run.
    const failures = new Map<Session.ID, string>()
    // Open only while a self-paced run is going: loop_wait records the agent's choice here.
    const paced = new Map<Session.ID, { wait?: Wait }>()
    let ids = 0

    const say = (sessionID: Session.ID, text: string) =>
      ctx.session.synthetic({ sessionID, text, description: text, resume: false })

    const finish = (sessionID: Session.ID, note: string) =>
      Effect.sync(() => {
        active.delete(sessionID)
        endings.set(sessionID, note)
      }).pipe(Effect.andThen(say(sessionID, note)))

    const send = (sessionID: Session.ID, text: string) => {
      if (!text.startsWith("/")) return ctx.session.prompt({ sessionID, text, delivery: "queue" })
      const [name = "", ...rest] = text.slice(1).split(/\s+/)
      return ctx.session.command({ sessionID, name, text: rest.join(" "), delivery: "queue" })
    }

    // One run. Returns the note that stops the loop, or undefined when it goes on.
    const runOnce = Effect.fnUntraced(function* (sessionID: Session.ID, id: number, run: Run) {
      failures.delete(sessionID)
      if (run.selfPaced) paced.set(sessionID, {})
      const text =
        run.selfPaced && !run.prompt.startsWith("/") ? `${run.prompt}\n\n${SELF_PACED_NOTE}` : run.prompt
      yield* send(sessionID, text)
      // Each run ends when the Session goes idle again.
      yield* ctx.session.wait({ sessionID })
      const wait = paced.get(sessionID)?.wait
      paced.delete(sessionID)
      const failure = failures.get(sessionID)
      failures.delete(sessionID)
      const current = active.get(sessionID)
      if (current?.id !== id) return undefined
      if (failure) return failure
      if (wait?.stop) return `Stopped: the agent ended the loop${wait.reason ? ` (${wait.reason})` : ""}.`
      if (wait?.seconds !== undefined) {
        active.set(sessionID, { ...current, intervalMs: wait.seconds * 1000, reason: wait.reason })
        yield* say(
          sessionID,
          `Next run in ${SessionRepeat.duration(wait.seconds * 1000)}${wait.reason ? `: ${wait.reason}` : ""}`,
        )
      } else if (run.selfPaced) {
        active.set(sessionID, { ...current, intervalMs: SessionRepeat.DEFAULT_INTERVAL_MS, reason: undefined })
      }
      return undefined
    })

    // The first run starts at once; each later run waits out the interval and the Session's idle time.
    const cycle = Effect.fnUntraced(function* (sessionID: Session.ID, id: number) {
      while (true) {
        const current = active.get(sessionID)
        if (current?.id !== id) return
        if (current.runs >= current.maxRuns)
          return yield* finish(sessionID, `Stopped after ${current.runs} runs (loop.max_runs).`)
        if (current.runs > 0) {
          active.set(sessionID, { ...current, nextAt: Date.now() + current.intervalMs })
          yield* Effect.sleep(current.intervalMs)
        }
        // Each run waits for the Session to go idle, so a loop never talks over work the user started.
        yield* ctx.session.wait({ sessionID })
        const before = active.get(sessionID)
        if (before?.id !== id) return
        const run: Run = { ...before, runs: before.runs + 1, nextAt: undefined }
        active.set(sessionID, run)
        yield* say(sessionID, `Run ${run.runs} of ${run.maxRuns}: ${run.prompt.slice(0, 80)} · /loop stop to end`)
        const stop = yield* runOnce(sessionID, id, run)
        if (stop) return yield* finish(sessionID, stop)
      }
    })

    const runLoop = (sessionID: Session.ID, id: number) =>
      cycle(sessionID, id).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.interrupt
            : Effect.logWarning("loop stopped after an error", { sessionID, cause }).pipe(
                Effect.andThen(finish(sessionID, "The loop stopped after an error.")),
              ),
        ),
      )

    const start = Effect.fn("LoopPlugin.start")(function* (
      sessionID: Session.ID,
      input: { readonly prompt: string; readonly intervalMs: number; readonly selfPaced: boolean },
    ) {
      const id = ++ids
      endings.delete(sessionID)
      failures.delete(sessionID)
      active.set(sessionID, {
        id,
        prompt: input.prompt,
        intervalMs: input.intervalMs,
        selfPaced: input.selfPaced,
        runs: 0,
        maxRuns: maxRuns(),
      })
      yield* say(
        sessionID,
        `Looping ${input.selfPaced ? "self-paced" : `every ${SessionRepeat.duration(input.intervalMs)}`}: ${input.prompt}\nStop it with /loop stop.`,
      )
      // A new loop replaces the old one: FiberMap interrupts the old fiber.
      yield* FiberMap.run(loops, sessionID, runLoop(sessionID, id))
    })

    const stop = Effect.fn("LoopPlugin.stop")(function* (sessionID: Session.ID) {
      const running = yield* FiberMap.has(loops, sessionID)
      active.delete(sessionID)
      paced.delete(sessionID)
      endings.delete(sessionID)
      yield* FiberMap.remove(loops, sessionID)
      yield* say(sessionID, running ? "Loop stopped." : "No loop is running.")
    })

    const report = (sessionID: Session.ID) =>
      say(sessionID, SessionRepeat.status(active.get(sessionID), endings.get(sessionID)))

    // loop_wait: records the agent's choice for the self-paced run that is going. The loop applies it when the run ends.
    const requestWait = (sessionID: Session.ID, input: typeof WaitInput.Type): string => {
      const entry = paced.get(sessionID)
      if (!entry) return "loop_wait only works inside a self-paced /loop run."
      const reason = input.reason?.trim().slice(0, 200) || undefined
      if (input.stop) {
        entry.wait = { stop: true, reason }
        return "The loop will stop after this run."
      }
      if (input.seconds !== undefined && Number.isFinite(input.seconds)) {
        const seconds = SessionRepeat.clampWait(input.seconds, minS())
        entry.wait = { seconds, reason }
        return `The next run starts in ${seconds} seconds.`
      }
      return "Give seconds, or stop: true."
    }

    yield* ctx.tool.transform((editor) => {
      if (!enabled()) return
      editor.add({
        name: "loop_wait",
        description: WAIT_DESCRIPTION,
        input: WaitInput,
        output: Schema.String,
        options: { codemode: false },
        execute: (input, context) => Effect.sync(() => ({ output: requestWait(context.sessionID, input) })),
      })
    })

    // A failed or interrupted run stops the loop; the feed only records the reason, the loop reads it after the run.
    yield* ctx.event
      .subscribe({ types: ["session.execution.failed", "session.execution.interrupted"] })
      .pipe(
        Stream.runForEach((event) =>
          Effect.sync(() => {
            const sessionID = event.data.sessionID
            if (!active.has(sessionID)) return
            if (event.type === "session.execution.failed") {
              const message = event.data.error.message
              failures.set(sessionID, `Stopped: the last run failed${message ? ` (${message})` : ""}.`)
            } else if (event.data.reason === "user") failures.set(sessionID, "Stopped: you interrupted a run.")
          }),
        ),
        Effect.forkScoped({ startImmediately: true }),
      )

    // Listed even when off, so that the user sees how to turn it on; running it then says so.
    yield* ctx.command.transform((editor) => {
      editor.add({
        name: "loop",
        description: "run a prompt again on an interval: [interval] <prompt> | stop",
        execute: (input) =>
          Effect.gen(function* () {
            if (!enabled())
              return yield* Effect.fail(
                new Error('/loop is off. Turn it on by removing "loop": { "enabled": false } from yukioshi.json.'),
              )
            const parsed = SessionRepeat.parse(input.prompt.text, minS())
            if (parsed.kind === "invalid") return yield* Effect.fail(new Error(parsed.message))
            if (parsed.kind === "stop") return yield* stop(input.sessionID)
            if (parsed.kind === "status") return yield* report(input.sessionID)
            if (parsed.kind === "start")
              return yield* start(input.sessionID, {
                prompt: parsed.prompt,
                intervalMs: parsed.intervalMs,
                selfPaced: parsed.selfPaced,
              })
          }),
      })
    })
  }),
})
