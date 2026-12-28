import { EOL } from "os"
import { Effect } from "effect"
import { YukiOshi } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"

export default Runtime.handler(
  Commands.commands.debug.commands.scrap,
  Effect.fn("cli.debug.scrap")(function* () {
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const projects = yield* Effect.promise(() => client.project.list())
    process.stdout.write(JSON.stringify(projects, null, 2) + EOL)
  }),
)
