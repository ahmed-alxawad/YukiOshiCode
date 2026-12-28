/**
 * The model's "sign in on this page": the saved sign-in of the origin is read from the keychain and given to the
 * program, which types it into the page after its own checks. The caller has asked the user first (the tool always
 * asks). The password is read here only, passed to the program, and never returned, logged or put in an error.
 */
import type { KeychainStore } from "../credential/keychain.js"
import { LoginError, loginFor, originOf } from "./login.js"

export interface SignInBrowser {
  login(origin: string, password: string, username?: string): Promise<void>
}

/**
 * Switched off (X176 not complete: the model-tool run with the real browser program and the terminal run of the
 * `browser login` command are missing). While false, the tool is not registered, no request is sent and the keychain
 * is not read. Turn it on only with those tests in place.
 */
export const SIGN_IN_ENABLED = false

/**
 * Fills the saved sign-in of `origin`. Returns "filled", or throws a LoginError that names the reason only.
 * `options.enabled` exists for the tests only; the tool never passes it, so the switch above decides.
 */
export async function fillSignIn(
  browser: SignInBrowser,
  store: KeychainStore,
  origin: string,
  options: { enabled?: boolean } = {},
): Promise<string> {
  if (!(options.enabled ?? SIGN_IN_ENABLED))
    throw new LoginError("site sign-ins are switched off in this version; nothing was typed")
  const exact = originOf(origin)
  const login = await loginFor(store, exact)
  if (login === undefined) throw new LoginError(`no sign-in is saved for ${exact}`)
  try {
    await browser.login(exact, login.password, login.username)
  } catch (error) {
    throw new LoginError(error instanceof Error ? error.message : "the sign-in was not filled")
  }
  return "filled"
}
