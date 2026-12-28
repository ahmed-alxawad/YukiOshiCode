import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { PermissionSaved } from "@yukioshi/core/permission/saved"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Project } from "@yukioshi/core/project"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionStore } from "@yukioshi/core/session/store"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { location } from "./fixture/location"
import { offlineModels } from "./fixture/models"
import { testEffect } from "./lib/effect"
import { globalProjectNode } from "./lib/project"

// Permission is a location service, so this harness pins the whole graph to one Location,
// the way permission.test.ts does.
const current = Layer.succeed(
  Location.Service,
  Location.Service.of(location({ directory: AbsolutePath.make("/project") })),
)
const configTest = Config.testLayer()
const it = testEffect(
  Layer.merge(
    AppNodeBuilder.build(
      LayerNode.group([
        Database.node,
        Bus.node,
        SessionStore.node,
        PermissionSaved.node,
        Agent.node,
        PluginHooks.node,
        Permission.node,
        Session.node,
      ]),
      [
        Location.node.replace(current),
        Config.node.replace(configTest),
        Project.node.replace(globalProjectNode),
        SessionExecution.node.replace(SessionExecution.noopLayer),
        offlineModels,
      ],
    ),
    configTest,
  ),
)

const sessionLocation = Location.Ref.make({ directory: AbsolutePath.make("/project") })

describe("Session.remove", () => {
  it.effect("clears the session's pending permission requests", () =>
    Effect.gen(function* () {
      const sessions = yield* Session.Service
      const permission = yield* Permission.Service
      const agents = yield* Agent.Service
      yield* agents.transform((editor) =>
        editor.update(Agent.ID.make("test"), (agent) => {
          agent.permissions = []
        }),
      )
      const session = yield* sessions.create({ location: sessionLocation, agent: Agent.ID.make("test") })

      // A standalone request, as POST /api/session/:id/permission creates: nothing awaits it.
      const asked = yield* permission.ask({
        sessionID: session.id,
        action: "shell",
        resources: ["echo hi"],
      })
      expect(asked.effect).toBe("ask")
      expect(yield* permission.forSession(session.id)).toHaveLength(1)

      yield* sessions.remove(session.id)

      expect(yield* permission.forSession(session.id)).toEqual([])
    }),
  )
})
