import { expect, test } from "bun:test"
import { BodyTimeoutError } from "../src/route/executor-service"

test("a stalled stream says how long it waited and which setting to raise", () => {
  expect(new BodyTimeoutError("chunk", 60_000).message).toBe(
    "Provider stream stalled: no data for 60000ms (raise the provider's chunkTimeout setting to wait longer)",
  )
})
