import { EOL } from "os"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { ServerConnection } from "../../../../services/server-connection"

export default Runtime.handler(
  Commands.commands.debug.commands.file.commands.list,
  Effect.fn("cli.debug.file.list")(function* (input) {
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const files = yield* Effect.promise(() =>
      client.file.list({ location: { directory: process.cwd() }, path: input.path }),
    )
    process.stdout.write(JSON.stringify(files, null, 2) + EOL)
  }),
)
