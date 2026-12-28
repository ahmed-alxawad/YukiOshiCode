import { expect, test } from "bun:test"
import { reconnectOptions } from "../src/client"

test("a reconnect does not carry the user's restartOlder answer, so a busy older backend asks again", () => {
  const options = reconnectOptions({ dataDir: "/x", restartOlder: true, keepRunning: true })
  expect("restartOlder" in options).toBe(false)
  expect(options.dataDir).toBe("/x")
  expect(options.keepRunning).toBe(true)
})
