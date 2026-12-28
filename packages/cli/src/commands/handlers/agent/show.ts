import { EOL } from "node:os"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
import { waitForPlugins } from "../../../services/plugin-startup"

export default Runtime.handler(
  Commands.commands.agent.commands.show,
  Effect.fn("cli.agent.show")(function* (input) {
    const { endpoint } = yield* ServerConnection.resolve()
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    yield* waitForPlugins(client, process.cwd())
    const response = yield* Effect.promise(() => client.agent.list({ location: { directory: process.cwd() } }))
    const agent = response.data.find((item) => item.name === input.name)
    if (!agent) {
      process.stderr.write(`Agent not found: ${input.name}. Run \`yukioshi agent list\` to see the agents.${EOL}`)
      process.exitCode = 1
      return
    }
    const rows: Array<[string, string]> = [
      ["name", agent.name],
      ["mode", agent.mode],
      ["hidden", String(agent.hidden)],
      ["description", agent.description ?? "-"],
      ["model", agent.model ? `${agent.model.providerID}/${agent.model.id}` : "inherit"],
      ["steps", agent.steps === undefined ? "default" : String(agent.steps)],
    ]
    for (const [key, value] of rows) process.stdout.write(`${key.padEnd(12)} ${value}${EOL}`)
  }),
)
