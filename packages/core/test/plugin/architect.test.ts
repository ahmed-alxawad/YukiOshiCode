import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { Model } from "@yukioshi/schema/model"
import { Provider } from "@yukioshi/schema/provider"
import { ArchitectPlugin } from "@yukioshi/core/plugin/architect"
import { it } from "../lib/effect"
import { denies, runAgentPlugin } from "./agent-registry"

const model = { providerID: Provider.ID.make("anthropic"), id: Model.ID.make("claude-sonnet-4-5") }

describe("architect plugin", () => {
  it.effect("makes the architect a read-only primary agent that may only hand its plan to the editor", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ArchitectPlugin.make({ plannerModel: model }))
      const planner = agents.get("architect")!
      expect(planner.mode).toBe("primary")
      expect(planner.model).toEqual(model)
      expect(denies(planner, "*", "*")).toBe(true)
      expect(planner.permissions).toContainEqual({ action: "subagent", resource: "architect-editor", effect: "allow" })
      expect(planner.system).toContain("architect-editor")
    }),
  )

  it.effect("keeps the editor hidden and gives it the model it was set", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ArchitectPlugin.make({ editorModel: model }))
      const editor = agents.get("architect-editor")!
      expect(editor.mode).toBe("subagent")
      expect(editor.hidden).toBe(true)
      expect(editor.model).toEqual(model)
      expect(agents.get("architect")?.model).toBeUndefined()
    }),
  )
})
