import { expect, test } from "bun:test"
import { ConfigProvider, Effect } from "effect"
import { Env } from "../src/env"

const readUsername = (env: Record<string, string>) =>
  Effect.runPromise(
    Env.username.pipe(Effect.provideService(ConfigProvider.ConfigProvider, ConfigProvider.fromUnknown(env))),
  )

test("server username comes from YUKIOSHI_SERVER_USERNAME and is unset by default", async () => {
  expect(await readUsername({})).toBeUndefined()
  expect(await readUsername({ YUKIOSHI_SERVER_USERNAME: "ops" })).toBe("ops")
})
