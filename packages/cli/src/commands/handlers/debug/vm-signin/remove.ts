// `yukioshi debug vm-signin remove <agent> [--engine podman|docker]`: removes one agent's sign-in after a typed yes.
import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { commandRemove } from "../../../../agents/vm-signin-run"

export default Runtime.handler(
  Commands.commands.debug.commands["vm-signin"].commands.remove,
  Effect.fn("cli.debug.vm-signin.remove")(function* (input) {
    process.exitCode = yield* Effect.promise(() => commandRemove(input))
  }),
)
