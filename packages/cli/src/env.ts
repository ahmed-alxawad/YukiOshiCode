import { Config } from "effect"

// Every environment variable the CLI reads, in one place. Consumers yield
// these instead of touching process.env so the full surface stays visible,
// typed, and redacted where secret.

// The yukioshi server password: sent by clients connecting to an explicit
// --server, and adopted by a manually run or standalone server. The legacy
// name is still honored.
export const password = Config.Redacted("YUKIOSHI_PASSWORD").pipe(
  Config.orElse(() => Config.Redacted("YUKIOSHI_SERVER_PASSWORD")),
  Config.withDefault(undefined),
)

// The basic-auth user name for a server. Unset means the fixed name "yukioshi".
export const username = Config.String("YUKIOSHI_SERVER_USERNAME").pipe(Config.withDefault(undefined))

/** The `-p` and `-u` of run and attach: they set the login of this process only, and are never logged. */
export function setLogin(login: { readonly password?: string; readonly username?: string }) {
  if (login.password !== undefined) {
    process.env.YUKIOSHI_SERVER_PASSWORD = login.password
    process.env.YUKIOSHI_PASSWORD = login.password
  }
  if (login.username !== undefined) process.env.YUKIOSHI_SERVER_USERNAME = login.username
}

export function session() {
  return Object.fromEntries(
    Object.entries(process.env).filter(
      (entry): entry is [string, string] =>
        entry[1] !== undefined && entry[0] !== "YUKIOSHI_PASSWORD" && entry[0] !== "YUKIOSHI_SERVER_PASSWORD",
    ),
  )
}

export * as Env from "./env"
