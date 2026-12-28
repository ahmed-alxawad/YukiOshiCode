export * as RepoMapInstructions from "./repo-map-instructions.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Global } from "@yukioshi/util/global"
import { Context, Effect, Layer, Schema } from "effect"
import { Config } from "../config.js"
import { Instructions } from "../instructions/index.js"
import { Location } from "../location.js"
import { SessionRepoMap } from "./repo-map.js"
import { RepoMapSettings } from "./repo-map-settings.js"

export interface Interface {
  readonly load: () => Effect.Effect<Instructions.List>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/RepoMapInstructions") {}

const key = Instructions.Key.make("core/repo-map")

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const location = yield* Location.Service
    const globalConfig = (yield* Global.Service).config
    const root = location.project.directory === "/" ? location.directory : location.project.directory

    return Service.of({
      load: Effect.fn("RepoMapInstructions.load")(function* () {
        return Instructions.make<string>({
          key,
          codec: Schema.toCodecJson(Schema.String),
          read: Effect.gen(function* () {
            const settings = RepoMapSettings.settings(yield* config.entries(), globalConfig)
            if (!settings.enabled) return Instructions.removed
            const text = SessionRepoMap.systemText(root, settings)
            return text ?? Instructions.removed
          }).pipe(Effect.orElseSucceed(() => Instructions.unavailable)),
          render: {
            initial: (text) => text,
            changed: (_previous, current) => current,
            removed: () => "The repo map is no longer shown. Re-read files instead of relying on it.",
          },
        })
      }),
    })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [Config.node, Global.node, Location.node] })
