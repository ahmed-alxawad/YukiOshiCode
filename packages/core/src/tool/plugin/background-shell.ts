export * as BackgroundShellTools from "./background-shell.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Shell as ShellSchema } from "@yukioshi/schema/shell"
import { Effect, Schema } from "effect"
import { Bus } from "../../bus.js"
import { Config } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"
import { Global } from "@yukioshi/util/global"
import { Flag } from "../../flag.js"
import { BackgroundShellLimits } from "../../shell/background-limits.js"
import { Shell } from "../../shell.js"
import { SessionSchema } from "../../session/schema.js"

// Tools for shell commands that run in the background: read their output, list them, stop them. Off unless the
// background_shell flag is on. Each job belongs to the session that started it.

const MAX_WAIT_SECONDS = 600
const MAX_REGEX_LENGTH = 300
const MAX_PAGE_BYTES = 65_536
const POLL_MS = 200

const Output = Schema.String

const MonitorInput = Schema.Struct({
  id: Schema.String.annotate({ description: "The shell ID returned when the command moved to the background" }),
  cursor: Schema.optional(Schema.Number).annotate({
    description: "Byte offset to read from: the cursor returned by the previous monitor call. Default 0.",
  }),
  until: Schema.optional(Schema.String).annotate({
    description:
      "A regular expression. Wait until new output matches it, or the command ends, or the timeout passes. Without it, a positive timeout waits for any new output.",
  }),
  match: Schema.optional(Schema.String).annotate({
    description: "A regular expression. Return only the output lines that match it.",
  }),
  timeout_seconds: Schema.optional(Schema.Number).annotate({
    description: `How long to wait, in seconds (0 to ${MAX_WAIT_SECONDS}). Default 0: return what is there now.`,
  }),
})

const JobStopInput = Schema.Struct({
  id: Schema.String.annotate({ description: "The shell ID of the background command to stop" }),
})

const JobListInput = Schema.Struct({})

const failure = (message: string) => new ToolFailure({ message })

export const compile = (source: string | undefined, name: string) => {
  if (source === undefined) return Effect.succeed(undefined)
  if (source.length > MAX_REGEX_LENGTH) return Effect.fail(failure(`${name} is too long (${MAX_REGEX_LENGTH} characters at most).`))
  try {
    return Effect.succeed(new RegExp(source))
  } catch (error) {
    return Effect.fail(failure(`${name} is not a valid regular expression: ${(error as Error).message}`))
  }
}

export const age = (ms: number) => {
  const seconds = Math.round(ms / 1000)
  return seconds < 90 ? `${seconds}s` : `${Math.round(seconds / 60)}m`
}

export const stateOf = (info: Pick<ShellSchema.Info, "status" | "exit">) =>
  info.status === "exited" ? `exited with code ${info.exit ?? "unknown"}` : info.status

const clamp = (value: number | undefined) => Math.min(Math.max(value ?? 0, 0), MAX_WAIT_SECONDS)

export const Plugin = {
  id: "opencode.tool.background-shell",
  effect: Effect.fn("BackgroundShellTools.Plugin")(function* (ctx: Context) {
    const shell = yield* Shell.Service
    const flags = yield* Flag.Service
    const config = yield* Config.Service
    // Config changes reload the tools, so the switch the config key sets is read as the agent sees it.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), (entries) =>
      BackgroundShellLimits.settings(false, entries).enabled,
    )

    // Only the session that started a command may read or stop it.
    const owned = (id: string, sessionID: SessionSchema.ID) =>
      shell.get(id as ShellSchema.ID).pipe(
        Effect.orElseSucceed(() => undefined),
        Effect.flatMap((info) => {
          if (info !== undefined && info.metadata.sessionID === sessionID) return Effect.succeed(info)
          return Effect.fail(failure(`No background job ${id} in this session.`))
        }),
      )

    const ownedList = (sessionID: SessionSchema.ID) =>
      shell.list().pipe(Effect.map((items) => items.filter((item) => item.metadata.sessionID === sessionID)))

    // Polls until the wait ends, and says why: a match, new output, the command ending, or the timeout.
    const wait = (
      id: ShellSchema.ID,
      cursor: number,
      until: RegExp | undefined,
      seconds: number,
    ): Effect.Effect<"match" | "output" | "exit" | "timeout"> =>
      Effect.gen(function* () {
        const deadline = Date.now() + seconds * 1000
        for (;;) {
          const info = yield* shell.get(id).pipe(Effect.orDie)
          const page = yield* shell.output(id, { cursor, limit: MAX_PAGE_BYTES }).pipe(Effect.orDie)
          if (until ? until.test(page.output) : page.output.length > 0) return until ? "match" : "output"
          if (info.status !== "running") return "exit"
          if (Date.now() >= deadline) return "timeout"
          yield* Effect.sleep(POLL_MS)
        }
      })

    // Start and exit lines of the commands started with background, from the shell's own events. A stop by the
    // agent is logged by job_stop.
    const launched = new Map<string, { sessionID: SessionSchema.ID; command: string; cwd: string }>()
    const bus = yield* Bus.Service
    const global = yield* Global.Service
    // A bus listener takes no services, so the audit line is given the ones it reads.
    const audited = (line: Effect.Effect<void, never, Config.Service | Global.Service>) =>
      line.pipe(Effect.provideService(Config.Service, config), Effect.provideService(Global.Service, global))
    const unsubscribe = yield* bus.listen((event) => {
      if (event.location?.directory !== ctx.location.directory) return Effect.void
      if (event.type === ShellSchema.Event.Created.type) {
        const { info } = event.data as { info: ShellSchema.Info }
        if (info.metadata.background !== true) return Effect.void
        const sessionID = info.metadata.sessionID as SessionSchema.ID | undefined
        if (typeof sessionID !== "string") return Effect.void
        launched.set(info.id, { sessionID, command: info.command, cwd: info.cwd })
        return audited(BackgroundShellLimits.audit("start", { id: info.id, sessionID, command: info.command, cwd: info.cwd }))
      }
      if (event.type === ShellSchema.Event.Exited.type) {
        const data = event.data as { id: string; exit?: number; status: string }
        const known = launched.get(data.id)
        if (!known) return Effect.void
        launched.delete(data.id)
        return audited(
          BackgroundShellLimits.audit(
            "exit",
            { id: data.id, sessionID: known.sessionID, command: known.command, cwd: known.cwd },
            { state: data.status, exit: data.exit },
          ),
        )
      }
      return Effect.void
    })
    yield* Effect.addFinalizer(() => unsubscribe)

    yield* ctx.tool
      .transform((editor) => {
        if (!BackgroundShellLimits.settings(flags.current().background_shell.enabled, loaded.entries).enabled) return
        editor.add({
          name: "monitor",
          description:
            "Read the new output of a background shell command since the cursor you pass (0 at first). With until, wait for a matching line, for new output with a positive timeout_seconds, or for the command to end. Returns the state, the next cursor and the output.",
          input: MonitorInput,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            Effect.gen(function* () {
              const info = yield* owned(input.id, context.sessionID)
              const until = yield* compile(input.until, "until")
              const match = yield* compile(input.match, "match")
              const seconds = clamp(input.timeout_seconds)
              const cursor = Math.max(input.cursor ?? 0, 0)
              const reason = seconds > 0 || until ? yield* wait(info.id, cursor, until, seconds) : "returned what was there"
              const page = yield* shell.output(info.id, { cursor, limit: MAX_PAGE_BYTES }).pipe(Effect.orDie)
              const latest = yield* shell.get(info.id).pipe(Effect.orDie)
              const lines = page.output.split("\n").filter((line) => match === undefined || match.test(line))
              const text = [
                `job: ${info.id}`,
                `state: ${stateOf(latest)}`,
                `wait: ${reason}`,
                `cursor: ${page.cursor}`,
                ...(page.truncated ? ["note: older output was cut off"] : []),
                "",
                lines.length > 0 ? lines.join("\n") : "(no new output)",
              ].join("\n")
              return { output: text }
            }).pipe(Effect.mapError((error) => (error instanceof ToolFailure ? error : failure(String(error))))),
        })
        editor.add({
          name: "job_list",
          description: "List the background shell commands of this session with their state, age and command.",
          input: JobListInput,
          output: Output,
          options: { codemode: false },
          execute: (_input, context) =>
            ownedList(context.sessionID).pipe(
              Effect.map((items) => {
                if (items.length === 0) return { output: "No background jobs." }
                const now = Date.now()
                const rows = items.map(
                  (item) => `${item.id}  ${stateOf(item)}  ${age(now - item.time.started)}  ${item.command}`,
                )
                return { output: rows.join("\n") }
              }),
            ),
        })
        editor.add({
          name: "job_stop",
          description: "Stop a background shell command of this session. Its process group is killed.",
          input: JobStopInput,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            Effect.gen(function* () {
              const info = yield* owned(input.id, context.sessionID)
              const stopped = info.status === "running" ? yield* shell.stop(info.id, "killed").pipe(Effect.orDie) : info
              if (info.status === "running")
                yield* audited(
                  BackgroundShellLimits.audit("stop", {
                  id: info.id,
                  sessionID: context.sessionID,
                  command: info.command,
                  cwd: info.cwd,
                }),
                )
              return { output: `job: ${stopped.id}\nstate: ${stateOf(stopped)}` }
            }),
        })
      })
      .pipe(Effect.orDie)
  }),
}
