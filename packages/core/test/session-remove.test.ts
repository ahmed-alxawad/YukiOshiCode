import { describe, expect } from "bun:test"
import { Context, Effect, Layer, Scope } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Database } from "@yukioshi/core/database/database"
import { Bus } from "@yukioshi/core/bus"
import { Form } from "@yukioshi/core/form"
import { Instance } from "@yukioshi/core/instance/service"
import { Location } from "@yukioshi/core/location"
import { Project } from "@yukioshi/core/project"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionModelTransport } from "@yukioshi/core/session/model-transport"
import { SessionProjector } from "@yukioshi/core/session/projector"
import { SessionStore } from "@yukioshi/core/session/store"
import { SessionEnvironment } from "@yukioshi/core/session/environment"
import { LocationServiceMap } from "@yukioshi/core/location-services"
import { testEffect } from "./lib/effect"
import { globalProjectNode } from "./lib/project"
import { offlineModels } from "./fixture/models"
import { tmpdirScoped } from "./fixture/tmpdir"

const closed: Session.ID[] = []
const transportScopes = new Set<Scope.Scope>()
const transport = Layer.effect(
  SessionModelTransport.Service,
  Effect.gen(function* () {
    const scope = yield* Scope.Scope
    transportScopes.add(scope)
    yield* Effect.addFinalizer(() => Effect.sync(() => transportScopes.delete(scope)))
    return SessionModelTransport.Service.of({
      context: () => Context.empty(),
      close: (sessionID) => Effect.sync(() => closed.push(sessionID)),
      closeAll: Effect.void,
    })
  }),
)
const it = testEffect(
  AppNodeBuilder.build(
    LayerNode.group([
      Database.node,
      Bus.node,
      SessionProjector.node,
      SessionStore.node,
      SessionEnvironment.node,
      Session.node,
      Instance.node,
      LocationServiceMap.node,
    ]),
    [
      Project.node.replace(globalProjectNode),
      SessionExecution.node.replace(SessionExecution.noopLayer),
      SessionModelTransport.node.replace(transport),
      offlineModels,
    ],
  ),
)

describe("Session.remove", () => {
  it.effect("removes a session and its children", () =>
    Effect.gen(function* () {
      const temporary = yield* tmpdirScoped()
      const location = Location.Ref.make({ directory: AbsolutePath.make(temporary.path) })
      const session = yield* Session.Service
      const parent = yield* session.create({ location })
      const child = yield* session.create({ parentID: parent.id })
      yield* session.environment({ sessionID: parent.id, variables: { SESSION_ENV: "parent" } })
      yield* session.environment({ sessionID: child.id, variables: { SESSION_ENV: "child" } })
      const locations = yield* LocationServiceMap.Service
      yield* Effect.acquireRelease(locations.contextEffect(location), () => locations.invalidate(location))
      closed.length = 0

      yield* session.remove(parent.id)

      expect((yield* session.list()).data).toEqual([])
      expect(closed).toEqual([parent.id, child.id])
      const environments = yield* SessionEnvironment.Service
      expect(yield* environments.get(parent.id)).toBeUndefined()
      expect(yield* environments.get(child.id)).toBeUndefined()
      expect(yield* Effect.result(session.get(parent.id))).toMatchObject({ _tag: "Failure" })
      expect(yield* Effect.result(session.get(child.id))).toMatchObject({ _tag: "Failure" })
    }),
  )

  it.live("removes unloaded sessions and children without initializing an instance", () =>
    Effect.gen(function* () {
      const temporary = yield* tmpdirScoped()
      const sessions = yield* Session.Service
      const locations = yield* LocationServiceMap.Service
      const parent = yield* sessions.create({
        location: Location.Ref.make({ directory: AbsolutePath.make(temporary.path) }),
      })
      const child = yield* sessions.create({ parentID: parent.id })
      closed.length = 0
      expect(yield* locations.keys).toEqual([])

      yield* sessions.remove(parent.id)

      expect(closed).toEqual([parent.id, child.id])
      expect(transportScopes.size).toBe(1)
      expect(yield* locations.keys).toEqual([])
      expect((yield* sessions.list()).data).toEqual([])
    }),
  )

  it.effect("clears the pending forms a removed session owned", () =>
    Effect.gen(function* () {
      const temporary = yield* tmpdirScoped()
      const location = Location.Ref.make({ directory: AbsolutePath.make(temporary.path) })
      const session = yield* Session.Service
      const parent = yield* session.create({ location })
      const locations = yield* LocationServiceMap.Service
      const context = yield* Effect.acquireRelease(locations.contextEffect(location), () =>
        locations.invalidate(location),
      )
      const forms = Context.get(context, Form.Service)
      const form = yield* forms.create({
        sessionID: parent.id,
        title: "Answer before deletion",
        fields: [{ key: "answer", type: "string" }],
      })
      expect((yield* forms.list({ sessionID: parent.id })).map((item) => item.id)).toEqual([form.id])

      yield* session.remove(parent.id)

      expect(yield* forms.list({ sessionID: parent.id })).toEqual([])
    }),
  )

  it.effect("fails when the session does not exist", () =>
    Effect.gen(function* () {
      const session = yield* Session.Service
      const sessionID = Session.ID.make("ses_missing")

      expect(yield* Effect.result(session.remove(sessionID))).toMatchObject({
        _tag: "Failure",
        failure: { _tag: "Session.NotFoundError", sessionID },
      })
    }),
  )

  it.effect("returns NotFoundError instead of a foreign-key defect when prompt races remove", () =>
    Effect.gen(function* () {
      const temporary = yield* tmpdirScoped()
      const location = Location.Ref.make({ directory: AbsolutePath.make(temporary.path) })
      const sessions = yield* Session.Service
      for (let i = 0; i < 10; i += 1) {
        const created = yield* sessions.create({ location })
        const [removeRes, promptRes] = yield* Effect.all(
          [
            Effect.result(sessions.remove(created.id)),
            Effect.result(sessions.prompt({ sessionID: created.id, text: `race-${i}`, resume: false })),
          ],
          { concurrency: "unbounded" },
        )
        expect(removeRes._tag).toBe("Success")
        if (promptRes._tag === "Failure") {
          expect(promptRes.failure._tag).toBe("Session.NotFoundError")
        }
      }
    }),
  )
})
