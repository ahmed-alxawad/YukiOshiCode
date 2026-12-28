// The background agents settings of one folder, read as the server reads them: the user's yukioshi.json and the
// project files of the folder, with the same trust rules. The CLI and the server share the reader in core.
import { Effect } from "effect"
import { Config } from "@yukioshi/core/config"
import { Location } from "@yukioshi/core/location"
import { AbsolutePath } from "@yukioshi/core/schema"
import { settings } from "@yukioshi/core/background-agents/settings-source"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"

export function folderSettings(directory: string, env: NodeJS.ProcessEnv = process.env) {
  return settings.pipe(
    Effect.provide(
      LayerNode.compile(LayerNode.group([Config.node]), {
        replacements: [
          Global.node.replace(Global.layerWith(env.YUKIOSHI_CONFIG_DIR ? { config: env.YUKIOSHI_CONFIG_DIR } : {})),
          Location.node.replace(Location.boundNode({ directory: AbsolutePath.make(directory) })),
        ],
      }),
    ),
  )
}
