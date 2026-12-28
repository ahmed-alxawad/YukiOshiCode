import { describe, expect, test } from "bun:test"
import { runArgs } from "../src/commands/handlers/watch"

describe("watch", () => {
  test("gives every run the permission mode, with the prompt last", () => {
    expect(runArgs("review", "openai/gpt-5", "fix it")).toEqual(["run", "--mode", "review", "--model", "openai/gpt-5", "fix it"])
    expect(runArgs("plan", undefined, "fix it")).toEqual(["run", "--mode", "plan", "fix it"])
    expect(runArgs("auto", undefined, "fix it")).toEqual(["run", "--mode", "auto", "fix it"])
  })
})
