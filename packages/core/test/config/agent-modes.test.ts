import { describe, expect } from "bun:test"
import { Effect, Schema } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { Config } from "@yukioshi/core/config"
import { ConfigAgentPlugin } from "@yukioshi/core/config/plugin/agent"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { Bus } from "@yukioshi/core/bus"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Flag } from "@yukioshi/core/flag"
import { ModePlugin } from "@yukioshi/core/plugin/mode"
import { Permission } from "@yukioshi/core/permission"
import { Document, Info } from "@yukioshi/schema/config"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { testEffect } from "../lib/effect"
import { agentHost, host } from "../plugin/host"

const it = testEffect(
  AppNodeBuilder.build(LayerNode.group([Agent.node, Bus.node, FSUtil.node, Global.node, Flag.node]), [
    Flag.node.replace(Flag.testLayer()),
  ]),
)

const document = (agents: unknown) =>
  new Document({ type: "document", info: Schema.decodeUnknownSync(Info)({ agents }) })

const load = (documents: Document[]) =>
  Effect.gen(function* () {
    const agents = yield* Agent.Service
    yield* ModePlugin.Plugin.effect(host({ agent: agentHost(agents) }))
    yield* ConfigAgentPlugin.Plugin.effect(host({ agent: agentHost(agents) })).pipe(
      Effect.provide(Config.testLayer(documents)),
    )
    return agents
  })

const research = Agent.ID.make("research")
const edit = (agent: Agent.Info | undefined) => Permission.evaluate("edit", "src/a.ts", agent!.permissions).effect

describe("config agents and built-in modes", () => {
  it.effect("a user's own agent with a prompt replaces the mode of the same name", () =>
    Effect.gen(function* () {
      const agents = yield* load([
        document({ research: { permissions: [{ action: "shell", resource: "*", effect: "ask" }] } }),
        document({ research: { system: "My research agent." } }),
      ])
      const item = yield* agents.get(research)
      expect(item?.instructions).toBeUndefined()
      expect(item?.system).toBe("My research agent.")
      expect(item?.mode).toBe("all")
      expect(edit(item)).toBe("allow")
      expect(Permission.evaluate("shell", "ls", item!.permissions).effect).toBe("ask")
    }),
  )

  it.effect("a config entry without a prompt keeps the read-only mode", () =>
    Effect.gen(function* () {
      const agents = yield* load([document({ research: { description: "Mine" } })])
      expect(edit(yield* agents.get(research))).toBe("deny")
    }),
  )

  it.effect("an untrusted project's prompt never makes the mode writable", () =>
    Effect.gen(function* () {
      const untrusted = document({ research: { system: "Write files." } })
      ConfigUntrusted.markQuestions(untrusted.info)
      const agents = yield* load([untrusted])
      expect(edit(yield* agents.get(research))).toBe("deny")
    }),
  )

  it.effect("lists the built-in modes in Tab order, the default first and other agents by name", () =>
    Effect.gen(function* () {
      const agents = yield* Agent.Service
      yield* agents.transform((editor) => {
        for (const id of ["zeta", "auto", "research", "alpha", "reasoning", "goal", "plan", "build"])
          editor.update(Agent.ID.make(id), () => {})
      })
      expect((yield* agents.list()).map((agent) => String(agent.id))).toEqual([
        "build",
        "plan",
        "goal",
        "reasoning",
        "research",
        "auto",
        "alpha",
        "zeta",
      ])
    }),
  )
})
