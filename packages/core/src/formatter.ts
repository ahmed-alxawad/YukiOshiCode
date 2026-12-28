export * as Formatter from "./formatter.js"

import { Context, Duration, Effect, Layer } from "effect"
import { ChildProcess } from "effect/process"
import path from "path"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { childEnvironment } from "@yukioshi/util/child-env"
import { Global } from "@yukioshi/util/global"
import { AppProcess } from "@yukioshi/util/process"
import type { FileAccess } from "./file-access.js"
import { Location } from "./location.js"
import type { Info } from "./formatter/builtins.js"
import { ProjectTrust } from "./project/trust.js"
import { State } from "./state.js"

type Data = {
  formatters: Info[]
}

// A formatter that runs longer than this is killed, so one stuck process cannot block every edit.
const DEFAULT_TIMEOUT_SECONDS = 60

function timeoutSeconds(env: NodeJS.ProcessEnv = process.env) {
  const seconds = Number(env.YUKIOSHI_FORMATTER_TIMEOUT_SECONDS)
  return Number.isFinite(seconds) && seconds > 0 ? seconds : DEFAULT_TIMEOUT_SECONDS
}

export type Editor = {
  set: (formatter: Info) => void
  remove: (name: string) => void
}

export interface Interface extends State.Transformable<Editor> {
  readonly file: (target: FileAccess.Target) => Effect.Effect<boolean>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/v2/Formatter") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const location = yield* Location.Service
    const processes = yield* AppProcess.Service
    const global = yield* Global.Service
    const commands = new WeakMap<Info, string[] | false>()
    const state = State.create<Data, Editor>({
      name: "formatter",
      initial: () => ({ formatters: [] }),
      editor: (editor) => ({
        set: (formatter) => {
          const index = editor.formatters.findIndex((item) => item.name === formatter.name)
          if (index === -1) editor.formatters.push(formatter)
          else editor.formatters[index] = formatter
        },
        remove: (name) => {
          editor.formatters = editor.formatters.filter((formatter) => formatter.name !== name)
        },
      }),
    })

    const command = Effect.fnUntraced(function* (formatter: Info) {
      const cached = commands.get(formatter)
      if (cached !== undefined) return cached
      const result = yield* formatter.enabled
      if (result !== false) commands.set(formatter, result)
      return result
    })

    const file = Effect.fn("Formatter.file")(function* (target: FileAccess.Target) {
      // A formatter is the server's own child, acting on the server's own disk.
      if (!target.environment.local) return false
      const filepath = target.absolute
      const extension = path.extname(filepath)
      const matching = state.get().formatters.filter((formatter) => formatter.extensions.includes(extension))

      for (const formatter of matching) {
        const enabled = yield* command(formatter)
        if (enabled === false) continue
        const cmd = enabled.map((argument) => argument.replace("$FILE", filepath))
        const allowed = yield* Effect.promise(() =>
          ProjectTrust.mayStartProgram(cmd[0]!, location.project.directory, global.state),
        )
        if (!allowed) {
          yield* Effect.logWarning("formatter not started: the project is not trusted", {
            formatter: formatter.name,
            hint: "run `yukioshi trust` in the project to let its own formatters run",
          })
          continue
        }
        yield* Effect.logInfo("formatting file", { file: filepath, command: cmd })
        const result = yield* processes
          .run(
            ChildProcess.make(cmd[0], cmd.slice(1), {
              cwd: location.directory,
              env: childEnvironment({ extra: formatter.environment }),
              extendEnv: false,
              stdin: "ignore",
              stdout: "ignore",
              stderr: "ignore",
            }),
            { timeout: Duration.seconds(timeoutSeconds()) },
          )
          .pipe(
            Effect.catch((error) =>
              Effect.logError("failed to format file", {
                file: filepath,
                command: cmd,
                error: `${error.message} (limit: YUKIOSHI_FORMATTER_TIMEOUT_SECONDS, default ${DEFAULT_TIMEOUT_SECONDS})`,
              }).pipe(Effect.as(undefined)),
            ),
          )
        if (!result) continue
        if (result.exitCode === 0) return true
        yield* Effect.logError("formatter exited unsuccessfully", {
          file: filepath,
          command: cmd,
          exitCode: result.exitCode,
        })
      }
      return false
    })

    return Service.of({ transform: state.transform, reload: state.reload, file })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Location.node, AppProcess.node, Global.node],
})
