// cli has no MCP SDK of its own; core's is used.
import { Server } from "../../../../core/node_modules/@modelcontextprotocol/server"
import { StdioServerTransport } from "../../../../core/node_modules/@modelcontextprotocol/server/dist/stdio.mjs"

const tools = Array.from({ length: 40 }, (_, index) => {
  const id = String(index).padStart(2, "0")
  return {
    name: `tool_${id}`,
    description: `Fixture operation ${id} for end-to-end MCP tool search coverage`,
    inputSchema: { type: "object" as const, properties: { value: { type: "string" } } },
  }
})

const server = new Server({ name: "e2e-tool-search", version: "1.0.0" }, { capabilities: { tools: {} } })

server.setRequestHandler("tools/list", () => Promise.resolve({ tools }))
server.setRequestHandler("tools/call", ({ params }) =>
  Promise.resolve({
    content: [{ type: "text" as const, text: `mcp-result:${params.name}:${JSON.stringify(params.arguments ?? {})}` }],
  }),
)

await server.connect(new StdioServerTransport())
