import { EOL } from "os"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
import { waitForPlugins } from "../../../services/plugin-startup"

export default Runtime.handler(
  Commands.commands.debug.commands.agent,
  Effect.fn("cli.debug.agent")(function* (input) {
    const { endpoint } = yield* ServerConnection.resolve()
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    yield* waitForPlugins(client, process.cwd())
    const response = yield* Effect.promise(() => client.agent.list({ location: { directory: process.cwd() } }))
    const agent = response.data.find((item) => item.id === input.name)
    if (!agent) {
      process.stderr.write(`Agent not found: ${input.name}${EOL}`)
      process.exitCode = 1
      return
    }
    process.stdout.write(JSON.stringify(agent, null, 2) + EOL)
  }),
)
