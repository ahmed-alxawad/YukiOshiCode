import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Effect, Option } from "effect"
import { EOL } from "node:os"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { waitForPlugins } from "../../services/plugin-startup"

export default Runtime.handler(
  Commands.commands.models,
  Effect.fn("cli.models")(function* (input) {
    const server = yield* ServerConnection.resolve()
    const client = OpenCode.make({
      baseUrl: server.endpoint.url,
      headers: Service.headers(server.endpoint),
    })
    // The server owns the catalog, so it does the fetching.
    if (input.refresh) {
      yield* Effect.promise(() => client.model.refresh())
      process.stderr.write("Models cache refreshed" + EOL)
    }
    yield* waitForPlugins(client, process.cwd())
    const response = yield* Effect.promise(() => client.model.list({ location: { directory: process.cwd() } }))
    const provider = Option.getOrUndefined(input.provider)
    if (provider !== undefined && !response.data.some((model) => model.providerID === provider))
      return yield* Effect.fail(
        new Error(
          `Provider not found: ${provider}. Run \`yukioshi models\` without an argument to list every model with its provider, or \`yukioshi providers login\` to add one.`,
        ),
      )
    const models = response.data
      .filter((model) => provider === undefined || model.providerID === provider)
      .toSorted((a, b) => `${a.providerID}/${a.id}`.localeCompare(`${b.providerID}/${b.id}`))
      .flatMap((model) => [
        `${model.providerID}/${model.id}`,
        ...(input.verbose ? [JSON.stringify(model, null, 2)] : []),
      ])
    if (models.length > 0) process.stdout.write(models.join(EOL) + EOL)
  }),
)
