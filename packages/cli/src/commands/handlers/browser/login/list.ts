import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { Effect } from "effect"
import { EOL } from "node:os"
import { listLogins } from "@yukioshi/core/browser-control/login"
import { keychain, report } from "./store"

async function run() {
  const origins = await listLogins(keychain())
  process.stdout.write(origins.length ? origins.join(EOL) + EOL : `No sign-ins saved.${EOL}`)
}

export default Runtime.handler(Commands.commands.browser.commands.login.commands.list, () =>
  Effect.promise(() => run().catch(report)),
)
