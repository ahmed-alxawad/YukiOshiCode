import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { ConfigAgentDefinition } from "@yukioshi/core/config/agent-definition"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { PermissionPolicy } from "@yukioshi/core/permission/policy"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Skill } from "@yukioshi/core/skill"
import { SkillInstructions } from "@yukioshi/core/skill/instructions"
import { it } from "../lib/effect"
import { readInitial } from "../lib/instructions"

const skill = (id: string) =>
  Skill.Info.make({
    id: Skill.ID.make(id),
    name: Skill.Name.make(id),
    description: `About ${id}`,
    path: AbsolutePath.make(path.resolve(`/skills/${id}/SKILL.md`)),
    content: `${id} guidance`,
  })

const layer = AppNodeBuilder.build(SkillInstructions.node, [
  Skill.node.replace(Layer.mock(Skill.Service, { list: () => Effect.succeed([skill("effect"), skill("denied")]) })),
])

describe("preloaded skills", () => {
  it.effect("puts the agent's skills into the instructions, without unknown and denied names", () =>
    Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const rendered = yield* instructions
        .load(PermissionPolicy.fromRules([{ action: "skill", resource: "denied", effect: "deny" }]), [
          " effect ",
          "effect",
          "denied",
          "nothing",
        ])
        .pipe(Effect.flatMap(readInitial))
      expect(rendered.text).toContain('<preloaded_skill name="effect">\neffect guidance\n</preloaded_skill>')
      expect(rendered.text.match(/<preloaded_skill /g)).toHaveLength(1)
    }).pipe(Effect.provide(layer)),
  )

  it.effect("reads the skills field of current and earlier agent files", () =>
    Effect.sync(() => {
      for (const data of [{ skills: ["effect"] }, { skills: ["effect"], temperature: 0.5 }]) {
        const outcome = ConfigAgentDefinition.fromFields({ name: "a", data, body: "x" })
        if (outcome._tag !== "Agent") throw new Error(outcome.reason)
        expect(outcome.agent.skills).toEqual(["effect"])
        expect(outcome.agent.request?.body?.skills).toBeUndefined()
      }
      expect(ConfigUntrusted.agent({ skills: ["effect", "project:own"] })).toEqual({ skills: ["effect"] })
    }),
  )
})
