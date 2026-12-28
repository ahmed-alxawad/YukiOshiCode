import path from "path"
import { describe, expect } from "bun:test"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { BundledSkillPlugin } from "@yukioshi/core/plugin/bundled-skill"
import { Skill } from "@yukioshi/core/skill"
import { FSUtil } from "@yukioshi/util/fs-util"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Effect } from "effect"
import { testEffect } from "../lib/effect"
import { host } from "./host"

const it = testEffect(AppNodeBuilder.build(LayerNode.group([Skill.node, FSUtil.node])))

describe("BundledSkillPlugin.Plugin", () => {
  it.effect("registers each bundled SKILL.md under its frontmatter name", () =>
    Effect.gen(function* () {
      const skill = yield* Skill.Service
      yield* BundledSkillPlugin.Plugin.effect(
        host({
          skill: {
            list: () => Effect.die("unused skill.list"),
            transform: skill.transform,
            reload: skill.reload,
          },
        }),
      )
      const skills = yield* skill.list()

      expect(skills).toContainEqual(
        expect.objectContaining({
          id: "nightmare",
          name: "nightmare",
          path: path.join(BundledSkillPlugin.BUNDLED_SKILLS_DIR, "nightmare", "SKILL.md"),
        }),
      )
      expect(skills).toContainEqual(
        expect.objectContaining({ id: "code-review", name: "engineering:code-review" }),
      )
    }),
  )

  it.effect("skips the folder's notes, which are not skills", () =>
    Effect.gen(function* () {
      const skill = yield* Skill.Service
      yield* BundledSkillPlugin.Plugin.effect(
        host({
          skill: {
            list: () => Effect.die("unused skill.list"),
            transform: skill.transform,
            reload: skill.reload,
          },
        }),
      )
      const ids = (yield* skill.list()).map((item) => item.id)

      expect(ids).not.toContain("README")
      expect(ids).not.toContain("CONNECTORS")
      expect(ids).not.toContain("NOTICE")
    }),
  )
})
