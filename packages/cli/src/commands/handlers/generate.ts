import { EOL } from "os"
import { Effect } from "effect"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"

type Operation = { operationId?: string; "x-codeSamples"?: unknown }
type OpenAPIDocument = { paths: Record<string, Record<string, Operation>> }

const methods = ["get", "post", "put", "delete", "patch"] as const

export default Runtime.handler(
  Commands.commands.generate,
  Effect.fn("cli.generate")(function* () {
    // Read the OpenAPI document of the running server and add a usage sample per operation.
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const response = yield* Effect.promise(() =>
      fetch(new URL("/openapi.json", endpoint.url), { headers: Service.headers(endpoint) }),
    )
    if (!response.ok) return yield* Effect.fail(new Error(`openapi.json returned ${response.status}`))
    const specs = (yield* Effect.promise(() => response.json())) as OpenAPIDocument
    for (const item of Object.values(specs.paths)) {
      for (const method of methods) {
        const operation = item[method]
        if (!operation?.operationId) continue
        operation["x-codeSamples"] = [
          {
            lang: "js",
            source: [
              `import { OpenCode } from "@yukioshi/client"`,
              ``,
              `const client = OpenCode.make({ baseUrl: "http://localhost:4096" })`,
              `await client.${operation.operationId}({`,
              `  ...`,
              `})`,
            ].join("\n"),
          },
        ]
      }
    }
    // Plain two-space JSON; the fork ran it through prettier, which is not a dependency of this package.
    process.stdout.write(JSON.stringify(specs, null, 2) + EOL)
  }),
)
