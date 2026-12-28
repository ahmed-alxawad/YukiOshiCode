import { expect, test } from "bun:test"
import { Effect } from "effect"
import { requireInteractive } from "../src/ui/prompt"

test("requireInteractive passes only with a terminal on stdin and stdout", async () => {
  const interactive = Boolean(process.stdin.isTTY && process.stdout.isTTY)
  const outcome = await Effect.runPromise(requireInteractive("needs a terminal")).then(
    () => "passed",
    (error: Error) => error.message,
  )
  expect(outcome).toBe(interactive ? "passed" : "needs a terminal")
})
