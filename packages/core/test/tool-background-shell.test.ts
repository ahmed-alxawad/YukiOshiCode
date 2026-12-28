import { describe, expect, test } from "bun:test"
import { Effect, Exit } from "effect"
import { ToolFailure } from "@yukioshi/ai/effect"
import { age, compile, stateOf } from "../src/tool/plugin/background-shell"

const run = <A>(effect: Effect.Effect<A, ToolFailure>) => Effect.runPromiseExit(effect)

describe("background shell tools: input checks", () => {
  test("compile returns no matcher when the pattern is absent", async () => {
    expect(await Effect.runPromise(compile(undefined, "until"))).toBeUndefined()
  })

  test("compile turns a pattern into a matcher", async () => {
    const matcher = await Effect.runPromise(compile("ready on port \\d+", "until"))
    expect(matcher?.test("ready on port 8080")).toBe(true)
  })

  test("compile fails with the name of the field when the pattern is not a regular expression", async () => {
    const exit = await run(compile("(unclosed", "match"))
    expect(Exit.isFailure(exit)).toBe(true)
    expect(JSON.stringify(exit)).toContain("match is not a valid regular expression")
  })

  test("compile refuses a pattern longer than 300 characters", async () => {
    const exit = await run(compile("a".repeat(301), "until"))
    expect(Exit.isFailure(exit)).toBe(true)
    expect(JSON.stringify(exit)).toContain("until is too long")
  })
})

describe("background shell tools: job state", () => {
  test("a running job shows its status", () => {
    expect(stateOf({ status: "running" })).toBe("running")
  })

  test("an exited job shows its exit code, or unknown when there is none", () => {
    expect(stateOf({ status: "exited", exit: 2 })).toBe("exited with code 2")
    expect(stateOf({ status: "exited" })).toBe("exited with code unknown")
  })

  test("age is in seconds up to 90 seconds, then in minutes", () => {
    expect(age(45_000)).toBe("45s")
    expect(age(600_000)).toBe("10m")
  })
})
