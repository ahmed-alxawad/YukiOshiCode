import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { Effect } from "effect"
import { EOL } from "node:os"
import { originOf, saveLogin } from "@yukioshi/core/browser-control/login"
import { keychain, report } from "./store"
import { readHidden } from "./secret"

async function run(input: Runtime.Input<typeof Commands.commands.browser.commands.login.commands.add>) {
  // Refuse before asking for the password: an address that is not an origin, or no keychain, saves nothing.
  originOf(input.origin)
  if (!(await keychain().isAvailable())) throw new Error("the keychain is not available; the sign-in was not saved")
  // The username is private too: it is typed hidden, never given as an argument (argv shows in the process list).
  const username = (await readHidden("Username (hidden, Enter for none): ")) || undefined
  const password = await readHidden("Password (hidden): ")
  if (password === "") throw new Error("no password given; nothing was saved")
  await saveLogin(keychain(), input.origin, { username, password })
  process.stdout.write(`Saved the sign-in for ${input.origin}.${EOL}`)
}

export default Runtime.handler(Commands.commands.browser.commands.login.commands.add, (input) =>
  Effect.promise(() => run(input).catch(report)),
)
