import { EOL } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { databasePath } from "../../../database-path"

export default Runtime.handler(
  Commands.commands.db.commands.path,
  Effect.fn("cli.db.path")(function* () {
    const global = yield* Global.Service
    process.stdout.write(databasePath(global.data) + EOL)
  }),
)
