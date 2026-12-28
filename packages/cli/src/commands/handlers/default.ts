import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { Config } from "../../config"
import { Context, Effect, FileSystem, Option, Queue, Schedule, Semaphore } from "effect"
import { CliError } from "effect/cli"
import { ServerConnection } from "../../services/server-connection"
import { ServiceConfig } from "../../services/service-config"
import { Updater } from "../../services/updater"
import { UpdatePreflight } from "../../services/update-preflight"
import { Npm } from "@yukioshi/util/npm"
import { YUKIOSHI_ARTIFACT, YUKIOSHI_CHANNEL, YUKIOSHI_HIGHLIGHTS, YUKIOSHI_VERSION } from "../../version"
import { Env } from "../../env"
import { Service } from "@yukioshi/client/effect/service"
import { OpenCode } from "@yukioshi/client/promise"
import { createWorktreeLocation, findSession } from "../../session-target"
import { resolveRunAgent } from "../../run/agent-check"
import { errorMessage } from "../../util/error"
import { interactiveProblem } from "../../ui/prompt"

export default Runtime.handler(Commands, (input) =>
  Effect.gen(function* () {
    const requestedDirectory = Option.getOrUndefined(input.directory)
    const requestedServer = Option.getOrUndefined(input.server)
    const session = Option.getOrUndefined(input.session)
    const model = Option.getOrUndefined(input.model)
    const agentName = Option.getOrUndefined(input.agent)
    const worktree = Option.getOrUndefined(input.worktree)
    const replay = Option.getOrUndefined(input.replay)
    const replayLimit = Option.getOrUndefined(input.replayLimit)
    const problem = startupProblem({ ...input, session, replay, replayLimit })
    if (problem) {
      process.stderr.write(problem + "\n")
      process.exitCode = 1
      return
    }
    const mini = (agent: string | undefined) =>
      Effect.flatMap(Effect.promise(() => import("./mini")), ({ startMini }) =>
        startMini({
          server: requestedServer,
          standalone: input.standalone,
          continue: input.continue,
          session,
          fork: input.fork,
          model,
          agent,
          prompt: Option.getOrUndefined(input.prompt),
          replay,
          replayLimit,
          demo: input.demo,
        }),
      )
    if (requestedDirectory !== undefined) {
      const isDirectory = yield* FileSystem.FileSystem.pipe(
        Effect.flatMap((fileSystem) => fileSystem.stat(requestedDirectory)),
        Effect.map((info) => info.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )
      // `yukioshi login` reads as a mistyped command more often than a directory, so answer with help, not ENOENT.
      if (!isDirectory)
        return yield* new CliError.ShowHelp({
          commandPath: [Commands.name],
          errors: [new CliError.ValidationError({ message: `No directory or command named "${requestedDirectory}"` })],
        })
      process.chdir(requestedDirectory)
    }
    // Checked before any background service starts, so a script that pipes or redirects the output gets a clear error.
    const terminal = interactiveProblem({ command: "yukioshi", stdin: !input.mini })
    if (terminal) {
      process.stderr.write(terminal + "\n")
      process.exitCode = 1
      return
    }
    // Mini looks the agent up itself. With --worktree it starts below, once the worktree exists.
    if (input.mini && worktree === undefined) return yield* mini(agentName)
    const preflight = UpdatePreflight.make()
    yield* Effect.addFinalizer(() => Effect.promise(() => preflight.close()))
    const serviceStarts = yield* Queue.unbounded<{
      readonly reason: "missing" | "version-mismatch"
      readonly previousVersion?: string
    }>()
    yield* Queue.take(serviceStarts).pipe(
      Effect.flatMap((event) => Effect.logInfo("background service starting", event)),
      Effect.forever,
      Effect.forkScoped,
    )
    // A start that is still waiting after a while says what it waits for and where the log is, instead of going silent.
    let stillStarting: ReturnType<typeof setTimeout> | undefined
    const server = yield* ServerConnection.resolve({
      server: requestedServer,
      standalone: input.standalone,
      mismatch: "replace",
      onStart: (reason, previousVersion) => {
        Queue.offerUnsafe(serviceStarts, { reason, previousVersion })
        if (reason === "version-mismatch" && preflight.begin(previousVersion)) return
        process.stderr.write(
          reason === "version-mismatch"
            ? "Restarting background server (version mismatch)...\n"
            : "Starting background server...\n",
        )
        stillStarting = setTimeout(
          () =>
            process.stderr.write(
              `Still waiting for the background server to answer. Its log: ${Global.Path.log}\n`,
            ),
          15_000,
        )
      },
    }).pipe(
      Effect.tapError(() =>
        Effect.promise(() => preflight.fail("YukiOshi update could not start the new background service")),
      ),
      Effect.ensuring(Effect.sync(() => clearTimeout(stillStarting))),
    )
    // --worktree starts in a new worktree of this project, so the session and its files live there.
    if (worktree !== undefined) {
      const created = yield* Effect.tryPromise({
        try: () =>
          createWorktreeLocation({
            client: OpenCode.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) }),
            location: { directory: process.cwd() },
            name: worktree === true ? undefined : worktree,
          }),
        catch: (cause) => new Error(errorMessage(cause)),
      })
      process.chdir(created.directory)
      if (input.mini) return yield* mini(agentName)
    }
    // --agent takes an id or a display name, as `run` does.
    const agent =
      agentName === undefined
        ? undefined
        : yield* Effect.tryPromise({
            try: () =>
              resolveRunAgent(
                OpenCode.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) }),
                process.cwd(),
                agentName,
              ),
            catch: (cause) => new Error(errorMessage(cause)),
          })
    // A missing --session ID becomes the ID of the session the first prompt creates.
    const sessionExists =
      session !== undefined &&
      (yield* Effect.tryPromise({
        try: () =>
          findSession(OpenCode.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) }), session),
        catch: (cause) => new Error(errorMessage(cause)),
      })) !== undefined
    const updater = yield* Updater.Service
    let installing: string | undefined
    let latest: Updater.RunResult | undefined
    const installListeners = new Set<(version: string) => void>()
    const resultListeners = new Set<(result: Updater.RunResult) => void>()
    // What an earlier check did. A release that can simply be installed opens the update dialog, the rest is a toast.
    const pending = yield* updater.notice()
    let notice: { message: string; variant: "info" | "warning" } | undefined
    if (
      pending?.outcome.kind === "available" &&
      pending.outcome.reason !== "not-writable" &&
      pending.outcome.reason !== "unknown-method"
    )
      latest = { type: "available", version: pending.outcome.version }
    else if (pending)
      notice = { message: pending.message, variant: pending.outcome.kind === "failed" ? "warning" : "info" }
    // Background checks, `/update` lookups, and manual installs take turns so two installs never overlap.
    const checking = yield* Semaphore.make(1)
    yield* updater
      .run((version) => {
        installing = version
        installListeners.forEach((notify) => notify(version))
      })
      .pipe(
        Effect.ensuring(Effect.sync(() => (installing = undefined))),
        Effect.tap((result) =>
          Effect.sync(() => {
            if (!result || (result.type === latest?.type && result.version === latest.version)) return
            latest = result
            resultListeners.forEach((notify) => notify(result))
          }),
        ),
        // Shown by this interface, so the next start does not repeat it.
        Effect.tap((result) => (result ? updater.notice() : Effect.void)),
        checking.withPermits(1),
        Effect.repeat(Schedule.spaced("10 minutes")),
        Effect.forkScoped({ startImmediately: true }),
      )
    preflight.loading()
    const config = yield* Config.Service
    const npm = yield* Npm.Service
    const fileSystem = yield* FileSystem.FileSystem
    const runServicePromise = Effect.runPromiseWith(Context.make(FileSystem.FileSystem, fileSystem))
    const context = yield* Effect.context<FileSystem.FileSystem>()
    const runFork = Effect.runForkWith(context)
    const runPromise = Effect.runPromiseWith(context)
    const service = server.service
    const channel = process.env.YUKIOSHI_TUI_CHANNEL ?? YUKIOSHI_CHANNEL
    const { run } = yield* Effect.promise(() => import("@yukioshi/tui"))
    yield* run({
      app: {
        name: process.env.YUKIOSHI_CLIENT ?? YUKIOSHI_ARTIFACT,
        version: YUKIOSHI_VERSION,
        channel,
        highlights: YUKIOSHI_HIGHLIGHTS,
      },
      server: {
        endpoint: server.endpoint,
        storageKey:
          requestedServer === undefined ? undefined : yield* ServiceConfig.storageKey(requestedServer, channel),
        // Managed and standalone servers run here; an explicit --server may be on another machine.
        local: requestedServer === undefined,
        service: service
          ? {
              reconnect: (signal) => runServicePromise(service.reconnect(), { signal }),
              restart: () => runServicePromise(service.restart()),
            }
          : undefined,
      },
      args: {
        continue: input.continue,
        sessionID: sessionExists ? session : undefined,
        newSessionID: sessionExists ? undefined : session,
        fork: input.fork,
        model,
        agent,
        prompt: Option.getOrUndefined(input.prompt),
        auto: input.auto || input.yolo || input.dangerouslySkipPermissions,
        verify: input.verify,
        skipVerify: input.skipVerify,
      },
      config: {
        path: config.path,
        get: () => runPromise(config.get()),
        update: (update) => runPromise(config.update(update)),
      },
      updater: {
        remote: requestedServer !== undefined,
        notice,
        subscribe: (notify) => {
          if (latest) notify(latest)
          resultListeners.add(notify)
          return () => resultListeners.delete(notify)
        },
        check: (signal, notify) => {
          if (installing) notify(installing)
          installListeners.add(notify)
          return runPromise(checking.withPermits(1)(updater.check()), { signal }).finally(() =>
            installListeners.delete(notify),
          )
        },
        apply: (version) => runPromise(checking.withPermits(1)(updater.apply(version))),
      },
      packages: {
        prepare: (spec, install = true) => runPromise(install ? npm.add(spec) : npm.resolve(spec)),
      },
      environment: requestedServer === undefined ? Env.session() : undefined,
      terminalHandoff: () => preflight.finish(),
      log: (level, message, tags) => {
        const effect =
          level === "debug"
            ? Effect.logDebug(message, tags)
            : level === "warn"
              ? Effect.logWarning(message, tags)
              : level === "error"
                ? Effect.logError(message, tags)
                : Effect.logInfo(message, tags)
        runFork(effect)
      },
    }).pipe(Effect.provide(LayerNode.compile(Global.node)))
  }),
)

/** Why the given combination of startup options cannot start, or undefined when it can. */
export function startupProblem(input: {
  readonly fork: boolean
  readonly continue: boolean
  readonly session?: string
  readonly mini: boolean
  readonly replay?: boolean
  readonly replayLimit?: number
  readonly demo: boolean
}) {
  if (input.fork && !input.continue && !input.session) return "--fork requires --continue or --session"
  if (input.mini) return
  if (input.replay === false) return "--no-replay requires --mini"
  if (input.replayLimit !== undefined) return "--replay-limit requires --mini"
  if (input.demo) return "--demo requires --mini"
}
