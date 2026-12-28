import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import { parseRequest } from "../../src/background-agents/request"

describe("the short name of Antigravity", () => {
  test("agy and antigravity make the same start request", async () => {
    const short = await Effect.runPromise(parseRequest({ action: "start", prompt: "check", agent: "agy" }))
    const full = await Effect.runPromise(parseRequest({ action: "start", prompt: "check", agent: "antigravity" }))
    expect(short).toEqual(full)
    expect(short).toMatchObject({ action: "start", agent: "antigravity" })
  })
})
