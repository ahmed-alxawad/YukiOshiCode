import { Context, Effect, FileSystem, Option } from "effect"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { Config } from "../../config"
import { resolve } from "@yukioshi/tui/config"
import { Global } from "@yukioshi/util/global"

export type MiniStart = {
  /** Server to attach to; unset uses the background service, or the global --server flag. */
  readonly server?: string
  readonly standalone?: boolean
  readonly continue: boolean
  readonly session?: string
  readonly fork: boolean
  readonly model?: string
  readonly agent?: string
  readonly prompt?: string
  readonly replay?: boolean
  readonly replayLimit?: number
  readonly demo: boolean
}

// The mini interface, shared by `mini`, `attach --mini` and `run --interactive`.
export const startMini = (input: MiniStart) =>
  Effect.gen(function* () {
    const { runMini, validateMiniTerminal } = yield* Effect.promise(() => import("../../mini"))
    yield* Effect.promise(async () => validateMiniTerminal())
    const server = yield* ServerConnection.resolve({
      mismatch: "replace",
      server: input.server,
      standalone: input.standalone,
    })
    const config = yield* Config.Service
    const global = yield* Global.Service
    const resolved = resolve(yield* config.get(), { terminalSuspend: process.platform !== "win32" })
    const fileSystem = yield* FileSystem.FileSystem
    const runServicePromise = Effect.runPromiseWith(Context.make(FileSystem.FileSystem, fileSystem))
    const service = server.service
    yield* Effect.promise(() =>
      runMini({
        server: {
          endpoint: server.endpoint,
          reconnect: service ? (signal) => runServicePromise(service.reconnect(), { signal }) : undefined,
        },
        continue: input.continue,
        session: input.session,
        fork: input.fork,
        model: input.model,
        agent: input.agent,
        prompt: input.prompt,
        replay: input.replay ?? resolved.mini?.replay ?? true,
        replayLimit: input.replayLimit ?? resolved.mini?.replay_limit,
        demo: input.demo,
        tuiConfig: resolved,
        config: {
          update: (update) => runServicePromise(config.update(update)),
        },
        paths: { home: global.home, state: global.state, log: global.log },
      }),
    )
  })

export default Runtime.handler(Commands.commands.mini, (input) =>
  startMini({
    continue: input.continue,
    session: Option.getOrUndefined(input.session),
    fork: input.fork,
    model: Option.getOrUndefined(input.model),
    agent: Option.getOrUndefined(input.agent),
    prompt: Option.getOrUndefined(input.prompt),
    replay: Option.getOrUndefined(input.replay),
    replayLimit: Option.getOrUndefined(input.replayLimit),
    demo: input.demo,
  }),
)
