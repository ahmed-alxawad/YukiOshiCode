import { createKeychainStore } from "@yukioshi/core/credential/keychain"
import { assertFakeStoreInTests } from "@yukioshi/core/browser-control/login"
import { SIGN_IN_ENABLED } from "@yukioshi/core/browser-control/sign-in"
import { EOL } from "node:os"

/** The OS keychain, the only place a site sign-in is kept. */
export const keychain = () => {
  // Switched off (see SIGN_IN_ENABLED): no command reads or writes the keychain.
  if (!SIGN_IN_ENABLED) throw new Error("site sign-ins are switched off in this version; nothing was saved")
  const store = createKeychainStore()
  // A test run never reaches the real keychain (see assertFakeStoreInTests); there is no fake to inject here.
  assertFakeStoreInTests(store)
  return store
}

/** Prints an error without any value the user typed: only the message of our own errors is shown. */
export function report(error: unknown) {
  const message = error instanceof Error ? error.message : "the command failed"
  process.stderr.write(`${message}${EOL}`)
  process.exitCode = 1
}
