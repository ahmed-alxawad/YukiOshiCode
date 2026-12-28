import { EOL } from "os"
import { Effect, Option } from "effect"
import { YukiOshi } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
// Pure helpers from the core package: the map is built and gated exactly as the session does.
import { SessionRepoMap } from "../../../../../core/src/session/repo-map"
import { RepoMapSettings } from "../../../../../core/src/session/repo-map-settings"

export default Runtime.handler(
  Commands.commands.debug.commands["repo-map"],
  Effect.fn("cli.debug.repoMap")(function* (input) {
    const global = yield* Global.Service
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const entries = yield* Effect.promise(() => client.config.get({ location: { directory: process.cwd() } }))
    const settings = RepoMapSettings.settings(entries as never, global.config)
    const tokens = Option.getOrUndefined(input.tokens) ?? settings.tokens ?? SessionRepoMap.DEFAULT_TOKENS
    process.stdout.write((SessionRepoMap.build(process.cwd(), tokens) || "No definitions found.") + EOL)
    process.stdout.write(`repo_map.enabled: ${settings.enabled === true}` + EOL)
  }),
)
