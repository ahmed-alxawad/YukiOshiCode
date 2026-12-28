export * as MemoryInstructions from "./instructions.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import type { Agent } from "@yukioshi/schema/agent"
import { Context, Effect, Layer, Schema } from "effect"
import { Config } from "../config.js"
import { Instructions } from "../instructions/index.js"
import { Location } from "../location.js"
import { Memory } from "./index.js"
import { MemorySettings } from "./settings.js"

export interface Interface {
  readonly load: () => Effect.Effect<Instructions.List>
  /** Memory kept for one agent (agent frontmatter `memory: user | project`); read only while memory is switched on. */
  readonly agent: (agent: Agent.Info) => Effect.Effect<Instructions.List>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/MemoryInstructions") {}

const key = Instructions.Key.make("core/project-memory")
const agentKey = Instructions.Key.make("core/agent-memory")

// Memory is sent whole each time it changes, so the model always has one current copy of it.
const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const memory = yield* Memory.Service
    const location = yield* Location.Service

    return Service.of({
      load: Effect.fn("MemoryInstructions.load")(function* () {
        return Instructions.make<string>({
          key,
          codec: Schema.toCodecJson(Schema.String),
          read: Effect.gen(function* () {
            const settings = MemorySettings.settings(yield* config.entries())
            if (!settings.enabled) return Instructions.removed
            const root = yield* memory.root(location)
            const text = yield* memory.prompt({ root, maxChars: settings.maxChars })
            return text ?? Instructions.removed
          }).pipe(Effect.orElseSucceed(() => Instructions.unavailable)),
          render: {
            initial: (text) => text,
            changed: (_previous, current) => current,
            removed: () => "Your saved project memory is no longer shown. Do not rely on facts from it.",
          },
        })
      }),
      agent: Effect.fn("MemoryInstructions.agent")(function* (agent) {
        return Instructions.make<string>({
          key: agentKey,
          codec: Schema.toCodecJson(Schema.String),
          read: Effect.gen(function* () {
            if (agent.memory === undefined) return Instructions.removed
            // Agent memory is memory too: it is read only when the user has switched memory on.
            const settings = MemorySettings.settings(yield* config.entries())
            if (!settings.enabled) return Instructions.removed
            const root = yield* memory.agentRoot(location, agent.memory, agent.id)
            const text = yield* memory.prompt({ root, maxChars: settings.maxChars })
            if (text === undefined) return Instructions.removed
            return text
              .replace(/project_memory/g, "agent_memory")
              .replace("about this project", `as the ${agent.name} agent`)
          }).pipe(Effect.orElseSucceed(() => Instructions.unavailable)),
          render: {
            initial: (text) => text,
            changed: (_previous, current) => current,
            removed: () => `Your saved ${agent.name} agent memory is no longer shown. Do not rely on facts from it.`,
          },
        })
      }),
    })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [Config.node, Memory.node, Location.node] })
