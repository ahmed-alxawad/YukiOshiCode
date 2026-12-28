import { Effect, Option } from "effect"
import { readFile } from "node:fs/promises"
import path from "node:path"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { Updater } from "../../services/updater"
import { errorMessage } from "../../util/error"

// `yukioshi batch file.jsonl`: the prompts of the file run one after another through the same path as
// `run --input-format stream-json`, with the flags and permissions of `run`. The whole file is checked before the
// first prompt runs, so a bad line runs nothing.
export default Runtime.handler(Commands.commands.batch, (input) =>
  Effect.gen(function* () {
    const { reportRunError, runPromptStream } = yield* Effect.promise(() => import("../../run/run"))
    const { parsePromptFile } = yield* Effect.promise(() => import("../../run/prompts"))
    // The file is relative to where the command was typed, so it is read before --dir changes the directory.
    const text = yield* Effect.promise(() => readFile(path.resolve(input.file), "utf8").catch(() => undefined))
    if (text === undefined) {
      reportRunError(input, `Cannot read the batch file: ${input.file}`)
      return
    }
    let prompts: string[]
    try {
      prompts = parsePromptFile(text)
    } catch (error) {
      reportRunError(input, errorMessage(error))
      return
    }
    const dir = Option.getOrUndefined(input.dir)
    if (dir !== undefined) {
      try {
        process.chdir(path.resolve(dir))
      } catch {
        reportRunError(input, `Directory not found: ${dir}. Pass an existing directory to --dir.`)
        return
      }
    }
    // The same update notice as run, on stderr, unless the output is JSON.
    if (input.format !== "json") {
      const updater = yield* Updater.Service
      const notice = yield* updater.notice()
      if (notice) process.stderr.write(notice.message + "\n")
      yield* updater.background()
    }
    const server = yield* ServerConnection.resolve({ autostart: false }).pipe(
      Effect.tapError((error) => Effect.logError("batch could not resolve its server", { cause: error })),
      Effect.catch((error) => Effect.sync(() => reportRunError(input, error.message))),
    )
    if (!server) return
    // Ctrl+C interrupts this fiber: the running prompt is cancelled and no further prompt starts.
    yield* Effect.callback<void>((resume) => {
      const controller = new AbortController()
      const done = runPromptStream(
        {
          server,
          message: [],
          file: [],
          format: input.format,
          continue: input.continue,
          session: Option.getOrUndefined(input.session),
          fork: input.fork,
          model: Option.getOrUndefined(input.model),
          agent: Option.getOrUndefined(input.agent),
          archived: input.archived,
          thinking: input.thinking,
          auto: input.auto || input.yolo || input.dangerouslySkipPermissions,
          verify: input.verify,
          skipVerify: input.skipVerify,
          mode: Option.getOrUndefined(input.mode),
          maxTurns: Option.getOrUndefined(input.maxTurns),
          maxCost: Option.getOrUndefined(input.maxCost),
          timeout: input.timeout,
          directory: undefined,
        },
        prompts,
        controller.signal,
      )
        .catch((error) => reportRunError(input, errorMessage(error)))
        .then(() => resume(Effect.void))
      return Effect.promise(() => {
        controller.abort()
        return done
      })
    })
  }),
)
