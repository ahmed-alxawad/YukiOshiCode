import { EOL } from "node:os"
import { Effect } from "effect"
import { YukiOshi, type McpServer } from "@yukioshi/client"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { Service } from "@yukioshi/client/effect/service"
import { ServerConnection } from "../../../services/server-connection"

export default Runtime.handler(
  Commands.commands.mcp.commands.debug,
  Effect.fn("cli.mcp.debug")(function* (input) {
    const { endpoint } = yield* ServerConnection.resolve()
    const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const response = yield* Effect.promise(() => client.mcp.list({ location: { directory: process.cwd() } }))
    const server = response.data.find((entry) => entry.name === input.name)
    if (!server) {
      process.stderr.write(`MCP server not found: ${input.name}. Run \`yukioshi mcp list\` to see the servers.${EOL}`)
      process.exitCode = 1
      return
    }
    // Only the status and the name leave the server: no token, header or secret is printed.
    process.stdout.write(`Server: ${server.name}${EOL}`)
    process.stdout.write(`Status: ${describe(server)}${EOL}`)
    if (server.status.status === "needs_auth") {
      process.stdout.write(`Next: run \`yukioshi mcp auth ${server.name}\`${EOL}`)
    }
  }),
)

function describe(server: McpServer) {
  switch (server.status.status) {
    case "failed":
      return `failed: ${server.status.error}`
    case "needs_auth":
      return `needs authentication: ${server.status.error}`
    default:
      return server.status.status
  }
}
