import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { Effect } from "effect"
import { EOL } from "node:os"
import { removeLogin } from "@yukioshi/core/browser-control/login"
import { keychain, report } from "./store"

async function run(input: Runtime.Input<typeof Commands.commands.browser.commands.login.commands.remove>) {
  await removeLogin(keychain(), input.origin)
  process.stdout.write(`Removed the sign-in for ${input.origin}.${EOL}`)
}

export default Runtime.handler(Commands.commands.browser.commands.login.commands.remove, (input) =>
  Effect.promise(() => run(input).catch(report)),
)
