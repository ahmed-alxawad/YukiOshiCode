import { describe, expect, test } from "bun:test"
import { BLUEPRINTS } from "@yukioshi/core/schedule/index"
import { resolveAddSource } from "../../src/schedule/command"

describe("schedule add --blueprint", () => {
  test("takes the schedule, prompt and name of the blueprint", () => {
    const blueprint = BLUEPRINTS[0]!
    expect(resolveAddSource({ blueprint: blueprint.id })).toEqual({
      schedule: blueprint.schedule,
      prompt: blueprint.prompt,
      name: blueprint.name,
    })
  })

  test("refuses a blueprint together with a cron or prompt", () => {
    expect(() => resolveAddSource({ blueprint: BLUEPRINTS[0]!.id, cron: "0 9 * * 1-5" })).toThrow("not both")
    expect(() => resolveAddSource({ blueprint: BLUEPRINTS[0]!.id, prompt: "x" })).toThrow("not both")
  })

  test("names the unknown blueprint and how to list them", () => {
    expect(() => resolveAddSource({ blueprint: "nope" })).toThrow("yukioshi schedule blueprints")
  })

  test("keeps the cron and prompt path and asks for both", () => {
    expect(resolveAddSource({ cron: "0 9 * * 1-5", prompt: "summarize" })).toEqual({
      schedule: "0 9 * * 1-5",
      prompt: "summarize",
    })
    expect(() => resolveAddSource({ cron: "0 9 * * 1-5" })).toThrow("--blueprint")
  })
})

describe("blueprint descriptions", () => {
  test("do not claim that no files change, since a prompt is no guarantee", () => {
    for (const blueprint of BLUEPRINTS) {
      expect(blueprint.description).not.toContain("Changes no files")
      expect(blueprint.description).toContain("Asks the model not to change files.")
    }
  })
})
