import { describe, expect, it } from "bun:test"
import { BLUEPRINTS, blueprintCron, findBlueprint, validateCron } from "../../src/schedule/index"

describe("schedule blueprints", () => {
  it("have unique ids and schedules that validate", () => {
    const ids = BLUEPRINTS.map((blueprint) => blueprint.id)
    expect(new Set(ids).size).toBe(ids.length)
    for (const blueprint of BLUEPRINTS) {
      expect(() => validateCron(blueprintCron(blueprint))).not.toThrow()
    }
  })

  it("only describe work and say that they change no files", () => {
    for (const blueprint of BLUEPRINTS) {
      expect(blueprint.prompt).toContain("Do not change any files")
    }
    expect(findBlueprint("hourly-test-check")?.schedule).toBe("every 1h")
    expect(findBlueprint("missing")).toBeUndefined()
  })
})
