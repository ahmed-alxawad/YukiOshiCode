import { EOL } from "os"
import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"

export default Runtime.handler(
  Commands.commands.debug.commands.startup,
  Effect.fn("cli.debug.startup")(function* () {
    process.stdout.write(performance.now().toString() + EOL)
  }),
)
