// `yukioshi status`: version, paths, background service state, model and sign-in names, printed without the TUI.
// It never starts the background service: when none is running, the model and sign-ins are left out.
import { oneLine } from "../../../support/terminal"
import { EOL } from "node:os"
import { YukiOshi } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Effect, Option } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { serviceState, versionLines } from "../../../support/diagnostics"
import { ServerConnection } from "../../../services/server-connection"
import { loadIntegrations } from "../auth/shared"

// Only names are printed: the model id and the integration and connection labels. Keys and tokens are never read out.
const runningDetails = Effect.fn("cli.status.details")(function* () {
  const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
  const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  const config = yield* Effect.promise(() => client.config.get({ location: { directory: process.cwd() } }))
  // The model comes from the config sources; a later source overrides an earlier one, so the last one wins.
  let model = "not set"
  for (const entry of config) {
    if (entry.type !== "document") continue
    const value = entry.info.model
    if (typeof value === "string") model = value
    else if (value !== undefined) model = `${value.providerID}/${value.model}`
  }
  const integrations = (yield* loadIntegrations(client)).filter((integration) => integration.connections.length > 0)
  const signIns = integrations.flatMap((integration) =>
    integration.connections.map(
      (connection) =>
        `${integration.name} (${connection.type === "credential" ? connection.label : connection.name})`,
    ),
  )
  return { model, signIns }
})

export default Runtime.handler(
  Commands.commands.status,
  Effect.fn("cli.status")(function* () {
    const lines = yield* versionLines()
    const service = yield* serviceState()
    process.stdout.write(lines.join(EOL) + EOL)
    process.stdout.write(`background service: ${service}${EOL}`)
    if (service === "stopped") {
      process.stdout.write(`model and sign-ins: not shown, the background service is not running${EOL}`)
      return
    }
    const details = yield* runningDetails().pipe(Effect.option)
    if (Option.isNone(details)) {
      process.stdout.write(`model and sign-ins: not available from the running service${EOL}`)
      return
    }
    process.stdout.write(`model: ${oneLine(details.value.model)}${EOL}`)
    if (details.value.signIns.length === 0) process.stdout.write(`sign-ins: none${EOL}`)
    else process.stdout.write(`sign-ins: ${details.value.signIns.map(oneLine).join(", ")}${EOL}`)
  }),
)
