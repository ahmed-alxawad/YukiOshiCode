export * as Ripgrep from "./ripgrep.js"

import { Context, Duration, Effect, Fiber, Layer, Schema, Stream } from "effect"
import { ChildProcess } from "effect/process"
import { Entry, Match } from "@yukioshi/schema/filesystem"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { collectStream, envTimeout, waitForAbort } from "@yukioshi/util/process"
import { TextBoundary } from "@yukioshi/util/text-boundary"
import type { Environment } from "./environment/index.js"
import { NonNegativeInt, PositiveInt, RelativePath } from "./schema.js"
import { RipgrepBinary } from "./ripgrep/binary.js"
import { RipgrepFallback } from "./ripgrep/fallback.js"
import { childEnvironment } from "@yukioshi/util/child-env"

/**
 * Small core-owned ripgrep execution adapter. It deliberately exposes raw
 * process-oriented rows, not model text or permission behavior. Search maps
 * these rows into filesystem results; leaf tools own
 * presentation and permission prompts.
 */

const ERROR_BYTES = 8 * 1024
export const MAX_SUBMATCHES = 100
export const MAX_LINE_CHARS = 2_000

// rg reports data that is not valid UTF-8 as base64 `bytes` instead of `text`.
const RawData = Schema.Union([Schema.Struct({ text: Schema.String }), Schema.Struct({ bytes: Schema.String })])

const RawMatch = Schema.Struct({
  type: Schema.Literal("match"),
  data: Schema.Struct({
    path: RawData,
    lines: RawData,
    line_number: PositiveInt,
    absolute_offset: NonNegativeInt,
    submatches: Schema.Array(
      Schema.Struct({
        match: RawData,
        start: NonNegativeInt,
        end: NonNegativeInt,
      }),
    ),
  }),
})
const decodeJsonRecord = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Unknown))

const rawText = (data: typeof RawData.Type) =>
  "text" in data ? data.text : Buffer.from(data.bytes, "base64").toString("utf8")

// A long line shows the part around its first match, not its start, which may be far from the match.
const around = (text: string, at: number) => {
  const start = Math.max(0, Math.min(at - MAX_LINE_CHARS / 2, text.length - MAX_LINE_CHARS))
  const rest = TextBoundary.tail(text, text.length - start)
  return (
    (start > 0 ? "..." : "") + TextBoundary.head(rest, MAX_LINE_CHARS) + (rest.length > MAX_LINE_CHARS ? "..." : "")
  )
}

// rg reports a match's start as a byte offset into the line, which is also its index when the line is ASCII.
const preview = (data: typeof RawData.Type, match = 0) => {
  if ("text" in data)
    return data.text.length <= MAX_LINE_CHARS
      ? data.text
      : around(
          data.text,
          Buffer.byteLength(data.text) === data.text.length
            ? match
            : new TextEncoder().encodeInto(data.text, new Uint8Array(match)).read,
        )
  const bytes = Buffer.from(data.bytes, "base64")
  const text = bytes.toString("utf8")
  return text.length <= MAX_LINE_CHARS ? text : around(text, bytes.subarray(0, match).toString("utf8").length)
}

export class Error extends Schema.TaggedError<Error>()("Ripgrep.Error", {
  message: Schema.String,
  cause: Schema.optional(Schema.Defect()),
}) {}

export class InvalidGlobError extends Error {}

export class InvalidPatternError extends Schema.TaggedError<InvalidPatternError>()("Ripgrep.InvalidPatternError", {
  pattern: Schema.String,
  message: Schema.String,
}) {}

export interface FindInput {
  readonly environment: Environment.Interface
  readonly cwd: string
  readonly pattern: string
  readonly limit: number
  readonly exclude?: readonly string[]
  readonly hidden?: boolean
  readonly follow?: boolean
  readonly signal?: AbortSignal
  readonly onEntry?: (entry: Entry) => Effect.Effect<void>
}

export interface GlobInput {
  readonly environment: Environment.Interface
  readonly cwd: string
  readonly pattern: string
  readonly limit: number
  readonly hidden?: boolean
  readonly follow?: boolean
  readonly signal?: AbortSignal
}

export interface GrepInput {
  readonly environment: Environment.Interface
  readonly cwd: string
  readonly pattern: string
  readonly file?: string
  readonly include?: string
  readonly literal?: boolean
  readonly caseSensitive?: boolean
  readonly limit: number
  readonly signal?: AbortSignal
}

export interface Interface {
  readonly find: (input: FindInput) => Effect.Effect<readonly Entry[], Error>
  readonly glob: (input: GlobInput) => Effect.Effect<readonly Entry[], Error>
  readonly grep: (input: GrepInput) => Effect.Effect<readonly Match[], Error | InvalidPatternError>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Ripgrep") {}

const failure = (message: string, cause?: unknown) => new Error({ message, cause })

const normalizePath = (value: string, environment: Environment.Interface) => {
  const path = environment.path.sep === "\\" ? value.replaceAll("\\", "/") : value
  return path.replace(/^(?:\.\/)+/u, "").replace(/^\/+/u, "")
}

const isInvalidPattern = (stderr: string) =>
  stderr.includes("regex parse error") || stderr.includes("error parsing regex")

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const binary = yield* RipgrepBinary.Service

    let warned = false
    // Runs `builtin` when this machine has no ripgrep and none can be installed; remote environments bring their own.
    const orBuiltin = <A, E>(
      environment: Environment.Interface,
      search: Effect.Effect<A, E>,
      builtin: Effect.Effect<A, E>,
    ) => {
      if (!environment.local || !environment.rg) return search
      return binary.filepath.pipe(
        Effect.matchEffect({
          onSuccess: () => search,
          onFailure: (error) =>
            Effect.gen(function* () {
              if (!warned) {
                warned = true
                yield* Effect.logWarning("ripgrep is not available, using the built-in search", { error })
              }
              return yield* builtin
            }),
        }),
      )
    }

    const builtinList = (input: RipgrepFallback.ListInput) =>
      Effect.tryPromise({
        try: (signal) =>
          RipgrepFallback.list({ ...input, signal: input.signal ? AbortSignal.any([signal, input.signal]) : signal }),
        catch: (cause) => failure("built-in search failed", cause),
      }).pipe(
        Effect.map((found) => found.map((relative) => Entry.make({ path: RelativePath.make(relative), type: "file" }))),
      )

    const builtinGrep = (input: GrepInput) =>
      Effect.gen(function* () {
        const regex = yield* Effect.try({
          try: () => RipgrepFallback.expression(input),
          catch: (cause) => new InvalidPatternError({ pattern: input.pattern, message: String(cause) }),
        })
        const found = yield* Effect.tryPromise({
          try: (signal) =>
            RipgrepFallback.grep(
              { ...input, signal: input.signal ? AbortSignal.any([signal, input.signal]) : signal },
              regex,
            ),
          catch: (cause) => failure("built-in search failed", cause),
        })
        return found.map((match) =>
          Match.make({
            entry: Entry.make({ path: RelativePath.make(match.path), type: "file" }),
            line: match.line,
            offset: match.offset,
            text: match.text,
            submatches: match.submatches,
          }),
        )
      })

    const run = <A>(input: {
      readonly environment: Environment.Interface
      readonly cwd: string
      readonly args: string[]
      readonly limit: number
      readonly signal?: AbortSignal
      readonly parse: (line: string) => Effect.Effect<A | undefined, Error>
      readonly pattern?: string
      readonly onItem?: (item: A) => Effect.Effect<void>
    }) => {
      const program = Effect.scoped(
        Effect.gen(function* () {
          const command = !input.environment.rg
            ? yield* failure(`Search is not available on ${input.environment.id} yet.`)
            : input.environment.local
              ? yield* binary.filepath
              : yield* input.environment.rg.pipe(
                  Effect.mapError((cause) => failure(`Unable to resolve ripgrep on ${input.environment.id}`, cause)),
                )
          const handle = yield* input.environment.spawner.spawn(
            ChildProcess.make(command, input.args, {
              cwd: input.cwd,
              env: childEnvironment(),
              extendEnv: false,
              stdin: "ignore",
            }),
          )
          const stderrFiber = yield* collectStream(handle.stderr, ERROR_BYTES).pipe(
            Effect.map((output) => output.buffer.toString("utf8")),
            Effect.forkScoped,
          )
          let observed = 0
          const rows = yield* Stream.decodeText(handle.stdout).pipe(
            Stream.splitLines,
            Stream.filter((line) => line.length > 0),
            Stream.mapEffect(input.parse),
            Stream.filter((row): row is A => row !== undefined),
            Stream.tap((row) => {
              if (!input.onItem || observed++ >= input.limit) return Effect.void
              return input.onItem(row)
            }),
            Stream.take(input.limit + 1),
            Stream.runCollect,
          )
          const truncated = rows.length > input.limit
          if (truncated) return rows.slice(0, input.limit)

          const code = yield* handle.exitCode
          const stderr = yield* Fiber.join(stderrFiber)
          if (code === 2) {
            // rg 13 omits the program name. Ignore-file diagnostics start with a path and line number.
            const prefix = /^(?:rg: )?error parsing glob /.exec(stderr)
            if (prefix) return yield* new InvalidGlobError({ message: stderr.slice(prefix[0].length).trimEnd() })
          }
          if (input.pattern && code === 2 && isInvalidPattern(stderr)) {
            return yield* new InvalidPatternError({ pattern: input.pattern, message: stderr.trim() })
          }
          if (code !== 0 && code !== 1 && code !== 2) {
            return yield* failure(stderr.trim() || `ripgrep failed with code ${code}`)
          }
          return code === 1 ? [] : rows
        }),
      )
      // A ripgrep that stops answering is stopped instead of holding the search forever. Override with YUKIOSHI_RIPGREP_TIMEOUT_MS.
      const limit = envTimeout("YUKIOSHI_RIPGREP_TIMEOUT_MS", 120_000)
      const bounded = program.pipe(
        Effect.timeoutOrElse({
          duration: limit,
          orElse: () =>
            Effect.fail(
              failure(
                `ripgrep (rg ${input.args.slice(0, 3).join(" ")}) timed out after ${Math.round(Duration.toMillis(limit) / 1000)}s and was stopped`,
              ),
            ),
        }),
      )
      const abortable = input.signal ? bounded.pipe(Effect.raceFirst(waitForAbort(input.signal))) : bounded
      return abortable.pipe(
        Effect.mapError((cause) =>
          cause instanceof Error || cause instanceof InvalidPatternError
            ? cause
            : failure("ripgrep execution failed", cause),
        ),
      )
    }

    return Service.of({
      glob: (input) =>
        orBuiltin(input.environment, run<string>({
          environment: input.environment,
          cwd: input.cwd,
          limit: input.limit,
          signal: input.signal,
          args: [
            "--no-config",
            "--files",
            ...(input.hidden ? ["--hidden"] : []),
            ...(input.follow ? ["--follow"] : []),
            `--glob=${input.pattern}`,
            // Positive globs override rg's hidden-file filter; exclude before applying the result limit.
            ...(input.hidden ? [] : ["--glob=!**/.*"]),
            "--glob=!**/.git/**",
            ".",
          ],
          parse: (line) => Effect.succeed(normalizePath(line, input.environment)),
        }).pipe(
          Effect.map((result) =>
            result.map((relative) =>
              Entry.make({
                path: RelativePath.make(relative),
                type: "file",
              }),
            ),
          ),
          Effect.catchTag("Ripgrep.InvalidPatternError", (cause) => Effect.fail(failure(cause.message, cause))),
        ), builtinList(input)),
      find: (input) =>
        orBuiltin(input.environment, run<Entry>({
          environment: input.environment,
          cwd: input.cwd,
          limit: input.limit,
          signal: input.signal,
          args: [
            "--no-config",
            "--files",
            ...(input.hidden ? ["--hidden"] : []),
            ...(input.follow ? ["--follow"] : []),
            ...(input.pattern === "*" ? [] : [`--glob=${input.pattern}`]),
            ...(input.exclude ?? []).map((pattern) => `--glob=!${pattern}`),
            "--glob=!**/.git/**",
            ".",
          ],
          parse: (line) => {
            const relative = normalizePath(line, input.environment)
            return Effect.succeed(
              Entry.make({
                path: RelativePath.make(relative),
                type: "file",
              }),
            )
          },
          onItem: input.onEntry,
        }).pipe(Effect.catchTag("Ripgrep.InvalidPatternError", (cause) => Effect.fail(failure(cause.message, cause)))),
          builtinList(input).pipe(
            Effect.tap((entries) => Effect.forEach(entries, (entry) => input.onEntry?.(entry) ?? Effect.void)),
          ),
        ),
      grep: (input) =>
        orBuiltin(input.environment, run({
          ...input,
          args: [
            "--no-config",
            "--json",
            "--hidden",
            "--no-messages",
            ...(input.literal ? ["--fixed-strings"] : []),
            ...(input.caseSensitive === false ? ["--ignore-case"] : []),
            ...(input.include ? [`--glob=${input.include}`] : []),
            "--glob=!**/.git/**",
            "--",
            input.pattern,
            input.file ?? ".",
          ],
          parse: (line) =>
            decodeJsonRecord(line).pipe(
              Effect.mapError((cause) => failure("Invalid ripgrep JSON output", cause)),
              Effect.flatMap((json) => {
                if (!json || typeof json !== "object" || !("type" in json) || json.type !== "match")
                  return Effect.undefined
                return Schema.decodeUnknownEffect(RawMatch)(json).pipe(
                  Effect.map((match) => ({
                    ...match.data,
                    lines: { text: preview(match.data.lines, match.data.submatches[0]?.start) },
                    path: { text: normalizePath(rawText(match.data.path), input.environment) },
                    submatches: match.data.submatches.slice(0, MAX_SUBMATCHES).map((submatch) => ({
                      ...submatch,
                      match: { text: rawText(submatch.match) },
                    })),
                  })),
                  Effect.mapError((cause) => failure("Invalid ripgrep match output", cause)),
                )
              }),
            ),
        }).pipe(
          Effect.map((result) =>
            result.map((match) =>
              Match.make({
                entry: Entry.make({
                  path: RelativePath.make(match.path.text),
                  type: "file",
                }),
                line: match.line_number,
                offset: match.absolute_offset,
                text: match.lines.text,
                submatches: match.submatches.map((submatch) => ({
                  text: submatch.match.text,
                  start: submatch.start,
                  end: submatch.end,
                })),
              }),
            ),
          ),
        ), builtinGrep(input)),
    })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [RipgrepBinary.node] })
