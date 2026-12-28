// `yukioshi debug agentd`: which agent backend program this build runs, and its version. Starts nothing.
import { EOL } from "os"
import { execFile } from "node:child_process"
import { Effect } from "effect"
import { installEmbedded } from "@yukioshi/agents"
import { childEnvironment } from "@yukioshi/util/child-env"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { embeddedBackend } from "../../../agent-backend/embedded"
import { backendProgram } from "../../../agents/backend-args"

export default Runtime.handler(
  Commands.commands.debug.commands.agentd,
  Effect.fn("cli.debug.agentd")(function* () {
    const program = yield* Effect.promise(() =>
      backendProgram({
        explicit: process.env.YUKIOSHI_AGENTD,
        embedded: embeddedBackend,
        dataDir: Global.Path.data,
        install: (embedded, dir) => installEmbedded(dir, embedded),
      }),
    )
    const version = yield* Effect.promise(
      () =>
        new Promise<string>((resolve, reject) =>
          execFile(program, ["--version"], { timeout: 10_000, env: childEnvironment() }, (error, stdout) =>
            error ? reject(new Error(`${program} did not answer --version: ${error.message}`)) : resolve(stdout.trim()),
          ),
        ),
    )
    process.stdout.write(`program: ${program}${EOL}version: ${version}${EOL}`)
  }),
)
