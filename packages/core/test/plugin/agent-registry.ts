import { Effect, Types } from "effect"
import { Agent } from "@yukioshi/core/agent"
import type { Plugin } from "@yukioshi/plugin/effect/plugin"
import { host } from "./host"

export type AgentInfo = Types.DeepMutable<Agent.Info>

/** Runs an agent plugin against an in-memory registry that creates defaults on update, as core's registry does. */
export const runAgentPlugin = Effect.fnUntraced(function* <R>(plugin: Plugin<R>) {
  const agents = new Map<string, AgentInfo>()
  yield* plugin.effect(
    host({
      agent: {
        get: () => Effect.die("unused agent.get"),
        list: () => Effect.die("unused agent.list"),
        reload: () => Effect.die("unused agent.reload"),
        transform: (callback) => {
          callback({
            list: () => [...agents.values()],
            get: (id) => agents.get(id),
            default: () => {},
            update: (id, update) => {
              const current = agents.get(id) ?? (Agent.Info.default(Agent.ID.make(id)) as AgentInfo)
              update(current)
              agents.set(id, current)
            },
            remove: (id) => {
              agents.delete(id)
            },
          })
          return Effect.succeed({ dispose: Effect.void })
        },
      },
    }),
  )
  return agents
})

export const denies = (agent: AgentInfo, action: string, resource: string) =>
  agent.permissions.some((rule) => rule.action === action && rule.resource === resource && rule.effect === "deny")
