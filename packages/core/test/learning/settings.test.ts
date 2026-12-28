import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Document, Info } from "@yukioshi/schema/config"
import { ConfigLearning } from "@yukioshi/schema/config/learning"
import { LearningSettings } from "../../src/learning/settings"

const global = path.join("/home/user", ".config", "yukioshi")
const at = (file: string, learning: ConfigLearning.Info) =>
  new Document({ type: "document", path: file as never, info: new Info({ learning }) })

describe("learned skills are switched on from the global config only", () => {
  test("a global document turns them on", () => {
    const entries = [at(path.join(global, "yukioshi.json"), new ConfigLearning.Info({ skills: true }))]
    expect(LearningSettings.skills(entries, global).enabled).toBe(true)
  })

  test("a project document cannot turn them on", () => {
    const entries = [at("/work/app/yukioshi.json", new ConfigLearning.Info({ skills: true }))]
    expect(LearningSettings.skills(entries, global).enabled).toBe(false)
  })
})

describe("learning nudges", () => {
  test("are off by default with the fork's thresholds, and the last document wins", () => {
    expect(LearningSettings.nudges([], global)).toEqual({ enabled: false, minToolCalls: 8, everyTurns: 20 })
    const entries = [
      at(path.join(global, "yukioshi.json"), new ConfigLearning.Info({ nudges: true, min_tool_calls: 3 })),
      at(path.join(global, "other.json"), new ConfigLearning.Info({ every_turns: 5 })),
    ]
    expect(LearningSettings.nudges(entries, global)).toEqual({ enabled: true, minToolCalls: 3, everyTurns: 5 })
  })

  test("a project document cannot turn them on or change their thresholds", () => {
    const entries = [at("/work/app/yukioshi.json", new ConfigLearning.Info({ nudges: true, every_turns: 5 }))]
    expect(LearningSettings.nudges(entries, global)).toEqual({ enabled: false, minToolCalls: 8, everyTurns: 20 })
  })
})
