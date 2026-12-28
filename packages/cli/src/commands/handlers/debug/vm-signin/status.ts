// `yukioshi debug vm-signin status [--engine podman|docker]`: per agent, whether the sign-in storage exists and is in use.
import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { commandStatus } from "../../../../agents/vm-signin-run"

export default Runtime.handler(
  Commands.commands.debug.commands["vm-signin"].commands.status,
  Effect.fn("cli.debug.vm-signin.status")(function* (input) {
    process.exitCode = yield* Effect.promise(() => commandStatus(input))
  }),
)
