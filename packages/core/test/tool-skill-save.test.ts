import { describe, expect } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { Effect, Layer } from "effect"
import { Config } from "@yukioshi/core/config"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Image } from "@yukioshi/core/image"
import { Permission } from "@yukioshi/core/permission"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { Skill } from "@yukioshi/core/skill"
import { LearnedSkills } from "@yukioshi/core/skill/learned"
import { Tool } from "@yukioshi/core/tool"
import { SkillSaveTool } from "@yukioshi/core/tool/plugin/skill-save"
import { Document, Info } from "@yukioshi/schema/config"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { tmpdirScoped } from "./fixture/tmpdir"
import { it } from "./lib/effect"
import { imagePassthrough } from "./lib/image"
import { permissionLayer } from "./lib/permission"
import { executeTool, registerToolPlugin, toolDefinitions, toolIdentity } from "./lib/tool"

const node = makeLocationNode({
  name: "test/skill-save-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(SkillSaveTool.Plugin)),
  deps: [Tool.node, Config.node, Global.node, Skill.node, Permission.node],
})

const secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789"

function scenario(enabled: boolean, deny: boolean) {
  return tmpdirScoped().pipe(
    Effect.flatMap((tmp) => {
      const config = path.join(tmp.path, "config")
      const data = path.join(tmp.path, "data")
      const assertions: Permission.AssertInput[] = []
      const permission = permissionLayer({
        assert: (input) =>
          Effect.sync(() => assertions.push(input)).pipe(
            Effect.andThen(
              deny
                ? Effect.fail(
                    new Permission.BlockedError({
                      rules: [],
                      permission: input.action,
                      resources: input.resources,
                      reason: "no",
                    }),
                  )
                : Effect.void,
            ),
          ),
      })
      const document = new Document({
        type: "document",
        path: AbsolutePath.make(path.join(config, "yukioshi.json")),
        info: new Info(enabled ? { learning: { skills: { enabled: true } } } : {}),
      })
      return Effect.gen(function* () {
        const tools = yield* Tool.Service
        const names = (yield* toolDefinitions(tools)).map((tool) => tool.name)
        const result = enabled
          ? yield* executeTool(tools, {
              sessionID: Session.ID.make("ses_skill_save_test"),
              ...toolIdentity,
              call: {
                type: "tool-call",
                id: "call-save",
                name: "skill_save",
                input: { action: "save", name: "release-steps", description: "Release it", content: `token ${secret}` },
              },
            })
          : undefined
        const saved = yield* Effect.promise(() => fs.readdir(data, { recursive: true }).catch(() => [] as string[]))
        const root = LearnedSkills.root(data)
        const files = saved.map((file) => path.join(data, file)).filter((file) => file.endsWith(".md"))
        const text = yield* Effect.promise(() => Promise.all(files.map((file) => fs.readFile(file, "utf8"))))
        return { names, result, assertions, files, root, text: text.join("\n") }
      }).pipe(
        Effect.provide(
          AppNodeBuilder.build(LayerNode.group([Tool.node, node]), [
            Config.node.replace(Config.testLayer([document])),
            Global.node.replace(Global.layerWith({ config, data })),
            Permission.node.replace(permission),
            Image.node.replace(imagePassthrough),
            Skill.node.replace(Layer.mock(Skill.Service, { get: () => Effect.succeed(undefined) })),
          ]),
        ),
      )
    }),
  )
}

describe("skill_save", () => {
  it.live("is not offered unless learned skills are on", () =>
    Effect.gen(function* () {
      expect((yield* scenario(false, false)).names).not.toContain("skill_save")
    }),
  )

  it.live("asks first, then writes only into the skill folder with secrets masked", () =>
    Effect.gen(function* () {
      const run = yield* scenario(true, false)
      expect(run.assertions.map((input) => input.action)).toEqual(["skill_save"])
      expect(run.files.length).toBeGreaterThan(0)
      expect(run.files.every((file) => file.startsWith(run.root + path.sep))).toBe(true)
      expect(run.text).not.toContain(secret)
      expect(JSON.stringify(run.assertions)).not.toContain(secret)
    }),
  )

  it.live("writes nothing when the user refuses", () =>
    Effect.gen(function* () {
      const run = yield* scenario(true, true)
      expect(run.result?.status).toBe("error")
      expect(run.files).toEqual([])
    }),
  )
})
