import { expect, test } from "bun:test"
import { Env } from "../src/env"

test("session environment omits server credentials", () => {
  const previousPassword = process.env.YUKIOSHI_PASSWORD
  const previousLegacyPassword = process.env.YUKIOSHI_SERVER_PASSWORD
  const previousValue = process.env.YUKIOSHI_SESSION_ENV_TEST
  process.env.YUKIOSHI_PASSWORD = "password"
  process.env.YUKIOSHI_SERVER_PASSWORD = "legacy"
  process.env.YUKIOSHI_SESSION_ENV_TEST = "included"

  const environment = Env.session()

  if (previousPassword === undefined) delete process.env.YUKIOSHI_PASSWORD
  else process.env.YUKIOSHI_PASSWORD = previousPassword
  if (previousLegacyPassword === undefined) delete process.env.YUKIOSHI_SERVER_PASSWORD
  else process.env.YUKIOSHI_SERVER_PASSWORD = previousLegacyPassword
  if (previousValue === undefined) delete process.env.YUKIOSHI_SESSION_ENV_TEST
  else process.env.YUKIOSHI_SESSION_ENV_TEST = previousValue

  expect(environment.YUKIOSHI_PASSWORD).toBeUndefined()
  expect(environment.YUKIOSHI_SERVER_PASSWORD).toBeUndefined()
  expect(environment.YUKIOSHI_SESSION_ENV_TEST).toBe("included")
})
