import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import path from "node:path"
import { Agent } from "@yukioshi/core/agent"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Environment } from "@yukioshi/core/environment/index"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { PermissionSaved } from "@yukioshi/core/permission/saved"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { ModePlugin } from "@yukioshi/core/plugin/mode"
import { PlanPlugin } from "@yukioshi/core/plugin/plan"
import { Project } from "@yukioshi/core/project"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionMessage } from "@yukioshi/core/session/message"
import { SessionMessageTable, SessionTable } from "@yukioshi/core/session/sql"
import { SessionStore } from "@yukioshi/core/session/store"
import { Global } from "@yukioshi/util/global"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { eq } from "drizzle-orm"
import { location } from "./fixture/location"
import { testEffect } from "./lib/effect"
import { host } from "./plugin/host"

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
      ]),
      [Location.node.replace(current), Config.node.replace(configTest)],
    ),
    configTest,
  ),
)

const home = "/home/ceiling"
const root = Session.ID.make("ses_root")
const child = Session.ID.make("ses_child")
const grandchild = Session.ID.make("ses_grandchild")

function session(id: Session.ID, agent: string, parentID?: Session.ID) {
  return Effect.gen(function* () {
    const { db } = yield* Database.Service
    yield* db
      .insert(ProjectTable)
      .values({ id: Project.ID.global, worktree: AbsolutePath.make("/project"), sandboxes: [] })
      .onConflictDoNothing()
      .run()
      .pipe(Effect.orDie)
    yield* db
      .insert(SessionTable)
      .values({
        id,
        parent_id: parentID,
        project_id: Project.ID.global,
        slug: "test",
        directory: "/project",
        title: "test",
        version: "test",
        agent: Agent.ID.make(agent),
      })
      .run()
      .pipe(Effect.orDie)
  })
}

const select = (id: Session.ID, agent: string) =>
  Database.Service.use(({ db }) =>
    db
      .update(SessionTable)
      .set({ agent: Agent.ID.make(agent) })
      .where(eq(SessionTable.id, id))
      .run()
      .pipe(Effect.orDie),
  )

/** A stored reply of `agent`, as the runner writes one before the reply's tools run. */
const reply = (id: Session.ID, agent: string, seq: number) =>
  Database.Service.use(({ db }) =>
    db
      .insert(SessionMessageTable)
      .values({
        id: SessionMessage.ID.make(`msg_${seq}`),
        session_id: id,
        type: "assistant",
        seq,
        time_created: seq,
        data: {
          agent,
          model: { id: "model", providerID: "provider" },
          content: [],
          time: { created: seq },
        } as never,
      })
      .run()
      .pipe(Effect.orDie),
  )

/** The real modes, and a subagent whose own file allows everything. */
const setup = (parent: string) =>
  Effect.gen(function* () {
    const agents = yield* Agent.Service
    const context = host({
      agent: {
        get: () => Effect.die("unused"),
        list: () => Effect.die("unused"),
        reload: () => Effect.die("unused"),
        transform: (callback) => agents.transform(callback as never) as never,
      },
      tool: {
        transform: () => Effect.die("unused"),
        reload: () => Effect.die("unused"),
        list: () => Effect.die("unused"),
        hook: () => Effect.succeed({ dispose: Effect.void }),
      },
    })
    yield* agents.transform((editor) => {
      for (const id of ["build", "loose", "careful"])
        editor.update(Agent.ID.make(id), (agent) => {
          agent.permissions = [{ action: "*", resource: "*", effect: "allow" }]
          if (id === "careful") agent.permissions.push({ action: "edit", resource: "*", effect: "deny" })
        })
    })
    yield* ModePlugin.Plugin.effect(context)
    yield* PlanPlugin.Plugin.effect(context).pipe(
      Effect.provideService(Global.Service, Global.Service.of({ ...Global.make(), home })),
      Effect.provideService(Environment.Service, Environment.make(Environment.localID, Environment.makeMemoryDriver())),
    )
    yield* Config.Test.use((config) => config.setEntries([]))
    yield* session(root, parent)
    yield* session(child, "loose", root)
    yield* session(grandchild, "loose", child)
  })

const ask = (sessionID: Session.ID, action = "edit", resource = "file") =>
  Permission.Service.use((service) => service.ask({ sessionID, action, resources: [resource] })).pipe(
    Effect.map((result) => result.effect),
  )

describe("subagents of a read-only mode", () => {
  for (const mode of ["plan", "reasoning", "research"]) {
    it.effect(`${mode}: no child or grandchild does what the mode may not`, () =>
      Effect.gen(function* () {
        yield* setup(mode)
        const saved = yield* PermissionSaved.Service
        yield* saved.add({ projectID: Project.ID.global, action: "edit", resources: ["*"] })
        for (const id of [child, grandchild]) {
          expect(yield* ask(id)).toBe("deny")
          expect(yield* ask(id, "delegate", "codex")).toBe("deny")
          expect(yield* ask(id, "subagent", "general")).toBe("deny")
          expect(yield* ask(id, "read")).toBe("allow")
        }
        const refused = yield* Permission.Service.use((service) =>
          service.assert({ sessionID: child, action: "edit", resources: ["file"] }),
        ).pipe(Effect.flip)
        expect(refused.message).toContain("mode refused this tool call")
      }),
    )
  }

  it.effect("plan: a subagent may still write the plan files", () =>
    Effect.gen(function* () {
      yield* setup("plan")
      expect(yield* ask(child, "edit", path.join(Global.make().data, "plans", "a.md"))).toBe("allow")
    }),
  )

  it.effect("switching the parent into a mode reaches its subagents, and leaving it frees them", () =>
    Effect.gen(function* () {
      yield* setup("build")
      expect(yield* ask(grandchild)).toBe("allow")
      yield* select(root, "plan")
      expect(yield* ask(grandchild)).toBe("deny")
      yield* select(root, "build")
      expect(yield* ask(grandchild)).toBe("allow")
    }),
  )

  it.effect("auto counts the mode the latest reply was routed to", () =>
    Effect.gen(function* () {
      yield* setup("auto")
      yield* reply(root, "plan", 1)
      expect(yield* ask(child)).toBe("deny")
      yield* reply(root, "build", 2)
      expect(yield* ask(child)).toBe("allow")
    }),
  )

  it.effect("a parent that picked another mode is not held to a default of plan before its first reply", () =>
    Effect.gen(function* () {
      yield* setup("build")
      const agents = yield* Agent.Service
      yield* agents.transform((editor) => editor.default(Agent.ID.make("plan")))
      expect(yield* ask(child)).toBe("allow")
    }),
  )

  it.effect("other parents do not limit a subagent", () =>
    Effect.gen(function* () {
      yield* setup("careful")
      expect(yield* ask(child)).toBe("allow")
    }),
  )

  const outside = (sessionID: Session.ID, target?: Session.ID) =>
    Permission.Service.use((service) => service.outside({ sessionID, target }))

  for (const mode of ["plan", "reasoning", "research"]) {
    it.effect(`${mode}: neither the mode nor its subagents reach outside their own subagents`, () =>
      Effect.gen(function* () {
        yield* setup(mode)
        const other = Session.ID.make("ses_other")
        yield* session(other, "build")
        for (const id of [root, child, grandchild]) {
          expect(yield* outside(id)).toContain("refused")
          expect(yield* outside(id, other)).toContain("refused")
          expect(yield* outside(id, id)).toBeUndefined()
        }
        expect(yield* outside(root, grandchild)).toBeUndefined()
        expect(yield* outside(child, root)).toContain("refused")
        expect(yield* ask(root, "delegate", "codex")).toBe("deny")
        expect(yield* ask(child, "shell", "yukioshi api post /api/session")).toBe("deny")
        expect(yield* ask(root, "shell", "yukioshi api post /api/session")).toBe("deny")
        expect(yield* ask(root, "shell", "yukioshi api get /api/session")).toBe("allow")
      }),
    )
  }

  it.effect("the plan permission mode reaches no other session either, and other modes do", () =>
    Effect.gen(function* () {
      yield* setup("build")
      expect(yield* outside(child)).toBeUndefined()
      expect(yield* ask(child, "shell", "yukioshi api post /api/session")).toBe("allow")
      yield* Database.Service.use(({ db }) =>
        db
          .update(SessionTable)
          .set({ permission_mode: "plan" })
          .where(eq(SessionTable.id, root))
          .run()
          .pipe(Effect.orDie),
      )
      expect(yield* outside(child)).toContain("Plan mode refused")
    }),
  )
})
