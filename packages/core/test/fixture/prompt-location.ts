import type { FileSystem } from "@yukioshi/core/filesystem"
import { Bus } from "@yukioshi/core/bus"
import { Image } from "@yukioshi/core/image"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { makeLocationServiceMap } from "./location-service-map"
import type { LocationServices } from "@yukioshi/core/location-services"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Skill } from "@yukioshi/core/skill"
import type { Location } from "@yukioshi/schema/location"
import { makeGlobalNode } from "@yukioshi/util/effect/app-node"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Effect, Layer } from "effect"

// Plain-prompt unit fixtures use virtual directories.
export const promptLocationNode = makeGlobalNode({
  service: LocationServiceMap.Service,
  layer: Layer.effect(
    LocationServiceMap.Service,
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      return yield* makeLocationServiceMap(
        (_ref: Location.Ref) =>
          LayerNode.compile(LayerNode.group([PluginHooks.node, Image.node, Skill.node, Plugin.node]), {
            replacements: [
              Bus.node.replace(Layer.succeed(Bus.Service, bus)),
              Plugin.node.replace(Layer.mock(Plugin.Service, { awaitActivation: Effect.void })),
            ],
          }) as unknown as Layer.Layer<LocationServices, FileSystem.DirectoryNotFoundError>,
      )
    }),
  ),
  deps: [Bus.node],
})
