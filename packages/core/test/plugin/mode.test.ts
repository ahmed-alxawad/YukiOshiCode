import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { ModePlugin } from "@yukioshi/core/plugin/mode"
import { it } from "../lib/effect"
import { denies, runAgentPlugin } from "./agent-registry"

describe("mode plugin", () => {
  it.effect("registers goal, reasoning and research as primary modes with their prompts", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ModePlugin.Plugin)
      for (const id of ["goal", "reasoning", "research"]) {
        expect(agents.get(id)?.mode).toBe("primary")
        expect(agents.get(id)?.hidden).toBeFalsy()
      }
      expect(agents.get("goal")?.instructions).toContain("# Goal Mode")
      expect(agents.get("reasoning")?.instructions).toContain("# Reasoning Mode")
      expect(agents.get("research")?.instructions).toContain("# Research Mode")
      for (const id of ["reasoning", "research"])
        expect(agents.get(id)?.instructions).toContain("do not edit files or change the system")
      // Auto has no prompt of its own: each message gets the prompt of the mode it is routed to.
      expect(agents.get("auto")?.instructions).toBeUndefined()
    }),
  )

  it.effect("keeps reasoning and research from editing, and only research may use the web", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ModePlugin.Plugin)
      const reasoning = agents.get("reasoning")!
      const research = agents.get("research")!
      expect(denies(reasoning, "edit", "*")).toBe(true)
      expect(denies(research, "edit", "*")).toBe(true)
      expect(denies(reasoning, "shell", "git reset --hard*")).toBe(true)
      expect(research.permissions).toContainEqual({ action: "websearch", resource: "*", effect: "allow" })
      expect(denies(agents.get("goal")!, "edit", "*")).toBe(false)
    }),
  )

  it.effect("denies auto everything but questions until a message is routed to a mode", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ModePlugin.Plugin)
      const auto = agents.get("auto")!
      expect(denies(auto, "*", "*")).toBe(true)
      expect(auto.permissions).toContainEqual({ action: "question", resource: "*", effect: "allow" })
    }),
  )

  it.effect("registers the hidden mode router that may not use tools", () =>
    Effect.gen(function* () {
      const agents = yield* runAgentPlugin(ModePlugin.Plugin)
      const router = agents.get("mode-router")!
      expect(router.hidden).toBe(true)
      expect(router.system).toContain("reply with exactly one word")
      expect(denies(router, "*", "*")).toBe(true)
    }),
  )
})
