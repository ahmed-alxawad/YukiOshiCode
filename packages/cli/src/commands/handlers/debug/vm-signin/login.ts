// `yukioshi debug vm-signin login <agent> --image <image> [--engine podman|docker] [-- words for the agent program]`:
// signs an agent in once, in the user's own terminal, inside a container that has only the agent's volume.
import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { commandLogin } from "../../../../agents/vm-signin-run"

export default Runtime.handler(
  Commands.commands.debug.commands["vm-signin"].commands.login,
  Effect.fn("cli.debug.vm-signin.login")(function* (input) {
    process.exitCode = yield* Effect.promise(() => commandLogin(input))
  }),
)
