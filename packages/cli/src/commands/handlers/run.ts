import { Effect, Option } from "effect"
import path from "node:path"
import { Commands } from "../commands"
import { loadMini } from "../mini-loader"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { Env } from "../../env"
import { Updater } from "../../services/updater"
import { errorMessage } from "../../util/error"

export default Runtime.handler(Commands.commands.run, (input) =>
  Effect.gen(function* () {
    const { reportRunError, runNonInteractive, runPromptStream } = yield* Effect.promise(() => import("../../run/run"))
    const { readPromptLines } = yield* Effect.promise(() => import("../../run/prompts"))
    // `--architect` reaches the server this run starts through the config layer, which reads YUKIOSHI_ARCHITECT.
    const architect = Option.getOrUndefined(input.architect)
    if (architect !== undefined) {
      const [planner, editor, ...extra] = architect.split(",")
      const valid = (value: string | undefined) => value === undefined || /^[^/\s]+\/\S+$/.test(value)
      const message = extra.length
        ? "--architect takes <planner>[,<editor>]"
        : !valid(planner) || !valid(editor)
          ? '--architect models must look like "provider/model", for example "anthropic/claude-sonnet-4-5"'
          : undefined
      if (message) {
        reportRunError(input, message)
        return
      }
      process.env.YUKIOSHI_ARCHITECT = architect
    }
    if (input.share) {
      reportRunError(input, "--share is not available in this build: sessions are not shared from this port")
      return
    }
    const command = Option.getOrUndefined(input.command)
    // `--mini` is the other name of `--interactive`.
    const interactive = input.interactive || input.mini
    const replayLimit = Option.getOrUndefined(input.replayLimit)
    if (!interactive && (Option.isSome(input.replay) || replayLimit !== undefined || input.demo)) {
      reportRunError(input, "--replay, --replay-limit and --demo require --mini")
      return
    }
    if (command !== undefined && interactive) {
      reportRunError(input, "--mini cannot be used with --command")
      return
    }
    if (Option.isSome(input.inputFormat) && interactive) {
      reportRunError(input, "--input-format cannot be used with --interactive")
      return
    }
    // stream-json is the same JSON-lines output as json: one line per event, written as the run goes.
    const format = input.format === "stream-json" ? "json" : input.format
    // JSON output never gets the notice.
    if (format !== "json") {
      const updater = yield* Updater.Service
      const notice = yield* updater.notice()
      if (notice) process.stderr.write(notice.message + "\n")
      yield* updater.background()
    }
    Env.setLogin({ password: Option.getOrUndefined(input.password), username: Option.getOrUndefined(input.username) })
    const attach = Option.getOrUndefined(input.attach)
    const dir = Option.getOrUndefined(input.dir)
    // A local --dir is entered before anything starts; with --attach it is a path on the remote server.
    if (dir !== undefined && attach === undefined) {
      try {
        process.chdir(path.resolve(dir))
      } catch {
        reportRunError(input, `Directory not found: ${dir}. Pass an existing directory to --dir.`)
        return
      }
    }
    // `--agents` agents reach this run's own server through YUKIOSHI_SESSION_AGENTS, which a background service or a
    // remote --attach server would not read, so such a run always starts a private server.
    const sessionAgents = Option.getOrUndefined(input.agents)
    if (sessionAgents !== undefined) {
      if (attach !== undefined) {
        reportRunError(input, "--agents cannot be combined with --attach: the agents must be defined on this run's server")
        return
      }
      const { parseSessionAgents } = yield* Effect.promise(() => import("@yukioshi/core/config/session-agents"))
      try {
        process.env.YUKIOSHI_SESSION_AGENTS = parseSessionAgents(sessionAgents)
      } catch (error) {
        reportRunError(input, error instanceof Error ? error.message : String(error))
        return
      }
    }
    if (interactive) {
      if (Option.isSome(input.mode)) {
        reportRunError(input, "--mode cannot be combined with --interactive; switch the mode in the interface")
        return
      }
      const { startMini } = yield* Effect.promise(() => loadMini())
      yield* startMini({
        server: attach,
        continue: input.continue,
        session: Option.getOrUndefined(input.session),
        fork: input.fork,
        model: Option.getOrUndefined(input.model),
        agent: Option.getOrUndefined(input.agent),
        prompt: input.message.join(" ") || undefined,
        replay: Option.getOrUndefined(input.replay),
        replayLimit,
        demo: input.demo,
      })
      return
    }
    // A one-off run uses the background service when it is already up, but never leaves a new one running.
    // --port and --attach choose their own server: --port starts a private one on that port.
    // Plugins never update on their own in a non-interactive run, and a private server started here inherits this.
    process.env.YUKIOSHI_NONINTERACTIVE = "1"
    const server = yield* ServerConnection.resolve({
      autostart: false,
      server: attach,
      standalone: attach === undefined && (Option.isSome(input.port) || sessionAgents !== undefined) ? true : undefined,
      port: attach === undefined ? Option.getOrUndefined(input.port) : undefined,
    }).pipe(
      Effect.tapError((error) => Effect.logError("run could not resolve its server", { cause: error })),
      Effect.catch((error) => Effect.sync(() => reportRunError(input, error.message))),
    )
    if (!server) return
    // SIGINT and SIGTERM interrupt this fiber. Interruption waits for the run to cancel its Session and
    // jobs, so the private server and the process shut down only after that.
    yield* Effect.callback<void>((resume) => {
      const controller = new AbortController()
      // --input-format stream-json reads one prompt per stdin line; every other run is a single prompt, as before.
      const launch =
        Option.isNone(input.inputFormat)
          ? runNonInteractive
          : (runInput: Parameters<typeof runNonInteractive>[0], signal: AbortSignal) =>
              runPromptStream(runInput, readPromptLines(process.stdin, signal), signal).catch((error) =>
                reportRunError(runInput, errorMessage(error)),
              )
      const done = launch(
        {
          server,
          message: [...input.message],
          command,
          continue: input.continue,
          session: Option.getOrUndefined(input.session),
          fork: input.fork,
          worktree: Option.getOrUndefined(input.worktree),
          model: Option.getOrUndefined(input.model),
          agent: Option.getOrUndefined(input.agent),
          format,
          timeout: input.timeout,
          file: [...input.file],
          title: Option.getOrUndefined(input.title),
          archived: input.archived,
          thinking: input.thinking,
          auto: input.auto || input.yolo || input.dangerouslySkipPermissions,
          verify: input.verify,
          skipVerify: input.skipVerify,
          summary: input.summary,
          mode: Option.getOrUndefined(input.mode),
          maxTurns: Option.getOrUndefined(input.maxTurns),
          maxCost: Option.getOrUndefined(input.maxCost),
          outputSchema: Option.getOrUndefined(input.outputSchema),
          directory: attach === undefined ? undefined : dir,
          variant: Option.getOrUndefined(input.variant),
        },
        controller.signal,
      ).then(() => resume(Effect.void))
      return Effect.promise(() => {
        controller.abort()
        return done
      })
    })
  }),
)
