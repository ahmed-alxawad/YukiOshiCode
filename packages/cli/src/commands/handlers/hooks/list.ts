import { oneLine } from "../../../support/terminal"
import { EOL } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { attempt } from "../skill/location"
import { formatInventory, inventory } from "../../../hooks/inventory"

export default Runtime.handler(
  Commands.commands.hooks.commands.list,
  Effect.fn("cli.hooks.list")(function* () {
    const global = yield* Global.Service
    const top = yield* attempt(() => ProjectTrust.resolveRoot(process.cwd()))
    const projectStatus = yield* attempt(() => ProjectTrust.status(top, global.state))
    const result = yield* attempt(() =>
      inventory({
        globalDirs: [global.config, path.join(global.home, ".yukioshi"), path.join(global.home, ".opencode")],
        projectDirs: [top, path.join(top, ".yukioshi"), path.join(top, ".opencode")],
        projectStatus,
      }),
    )
    for (const line of formatInventory(result)) process.stdout.write(oneLine(line) + EOL)
  }),
)
