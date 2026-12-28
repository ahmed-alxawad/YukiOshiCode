import { EOL } from "os"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { ServerConnection } from "../../../../services/server-connection"

export default Runtime.handler(
  Commands.commands.debug.commands.file.commands.search,
  Effect.fn("cli.debug.file.search")(function* (input) {
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const results = yield* Effect.promise(() =>
      client.file.find({ location: { directory: process.cwd() }, query: input.query }),
    )
    process.stdout.write(results.data.map((item) => item.path).join(EOL) + EOL)
  }),
)
