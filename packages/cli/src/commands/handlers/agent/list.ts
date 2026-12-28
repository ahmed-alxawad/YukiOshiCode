import { EOL } from "node:os"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
import { waitForPlugins } from "../../../services/plugin-startup"

export default Runtime.handler(
  Commands.commands.agent.commands.list,
  Effect.fn("cli.agent.list")(function* () {
    const { endpoint } = yield* ServerConnection.resolve()
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    yield* waitForPlugins(client, process.cwd())
    const response = yield* Effect.promise(() => client.agent.list({ location: { directory: process.cwd() } }))
    const agents = response.data.toSorted((a, b) => a.name.localeCompare(b.name))
    if (agents.length === 0) {
      process.stdout.write("No agents found" + EOL)
      return
    }
    const width = Math.max(...agents.map((agent) => agent.name.length))
    for (const agent of agents) {
      const hidden = agent.hidden ? " (hidden)" : ""
      process.stdout.write(`${agent.name.padEnd(width)}  ${agent.mode}${hidden}  ${agent.description ?? ""}${EOL}`)
    }
  }),
)
