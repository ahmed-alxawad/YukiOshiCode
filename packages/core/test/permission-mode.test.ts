import { describe, expect } from "bun:test"
import { Effect, Layer, Schema } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import type { PermissionMode } from "@yukioshi/core/permission/mode"
import { PermissionSaved } from "@yukioshi/core/permission/saved"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Project } from "@yukioshi/core/project"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionTable } from "@yukioshi/core/session/sql"
import { SessionStore } from "@yukioshi/core/session/store"
import { Document, Info } from "@yukioshi/schema/config"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { eq } from "drizzle-orm"
import { location } from "./fixture/location"
import { testEffect } from "./lib/effect"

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

const MODES = ["manual", "auto", "auto-all", "plan", "review"] as const
const root = Session.ID.make("ses_test")
const rules: Permission.Ruleset = [
  { action: "edit", resource: "secret", effect: "deny" },
  { action: "edit", resource: "open", effect: "allow" },
]

function session(id: Session.ID, parentID?: Session.ID) {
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
        agent: Agent.ID.make("test"),
      })
      .run()
      .pipe(Effect.orDie)
  })
}

function setMode(mode: PermissionMode.Mode | null, id = root) {
  return Database.Service.use(({ db }) =>
    db.update(SessionTable).set({ permission_mode: mode }).where(eq(SessionTable.id, id)).run().pipe(Effect.orDie),
  )
}

const setup = (mode: PermissionMode.Mode) =>
  Effect.gen(function* () {
    yield* session(root)
    yield* setMode(mode)
    const agents = yield* Agent.Service
    yield* agents.transform((editor) =>
      editor.update(Agent.ID.make("test"), (agent) => {
        agent.permissions = [...rules]
      }),
    )
    yield* Config.Test.use((config) => config.setEntries([]))
  })

/** A reviewer that allows everything and remembers what it was asked. */
const reviewer = (verdict: "allow" | "deny" | "ask" = "allow") =>
  Effect.gen(function* () {
    const hooks = yield* PluginHooks.Service
    const seen: string[] = []
    yield* hooks.register("permission", "review", (event) =>
      Effect.sync(() => {
        seen.push(event.action)
        event.verdict = verdict
        event.reason = "because"
      }),
    )
    return seen
  })

const ask = (input: Partial<Permission.AssertInput> = {}) =>
  Permission.Service.use((service) =>
    service.ask({ sessionID: root, action: "edit", resources: ["file"], ...input }),
  ).pipe(Effect.map((result) => result.effect))

const allows = (action = "edit", resources = ["file"]) =>
  Permission.Service.use((service) => service.allows({ sessionID: root, action, resources }))

const hardBlock = { action: "shell", resources: ["rm -rf /"] }
const denied = { resources: ["secret"] }
const question = { resources: ["file"] }
const forced = { resources: ["file"], metadata: { private_address: { force_prompt: true } } }
const lowQuestion = { action: "read", resources: ["file"] }

const expected: Record<PermissionMode.Mode, Record<"hard" | "denied" | "question" | "forced" | "low", typeof Permission.Effect.Type>> = {
  manual: { hard: "deny", denied: "deny", question: "ask", forced: "ask", low: "ask" },
  auto: { hard: "deny", denied: "deny", question: "ask", forced: "ask", low: "allow" },
  "auto-all": { hard: "deny", denied: "deny", question: "allow", forced: "ask", low: "allow" },
  plan: { hard: "deny", denied: "deny", question: "deny", forced: "deny", low: "ask" },
  review: { hard: "deny", denied: "deny", question: "allow", forced: "ask", low: "ask" },
}

describe("permission modes", () => {
  for (const mode of MODES) {
    it.effect(`${mode}: hard block, deny rule, question, forced question`, () =>
      Effect.gen(function* () {
        yield* setup(mode)
        const seen = yield* reviewer()
        expect({
          hard: yield* ask(hardBlock),
          denied: yield* ask(denied),
          question: yield* ask(question),
          forced: yield* ask(forced),
          low: yield* ask(lowQuestion),
        }).toEqual(expected[mode])
        // Only the plain question reaches the reviewer: not a block, a deny rule or a forced question.
        expect(seen).toEqual(mode === "review" ? ["edit"] : [])
      }),
    )
  }

  it.effect("leaving the sandbox is asked in every mode that does not refuse it, whatever the rules allow", () =>
    Effect.gen(function* () {
      yield* setup("auto-all")
      yield* (yield* Agent.Service).transform((editor) =>
        editor.update(Agent.ID.make("test"), (agent) => {
          agent.permissions = [{ action: "*", resource: "*", effect: "allow" }]
        }),
      )
      const escape = { action: "sandbox_escape", resources: ["open"] }
      expect(yield* ask(escape)).toBe("ask")
      expect(yield* ask(escape).pipe(Effect.provideService(Permission.Unattended, []))).toBe("deny")
      yield* setMode("plan")
      expect(yield* ask(escape)).toBe("deny")
    }),
  )

  it.effect("plan and review hold for actions the rules allow", () =>
    Effect.gen(function* () {
      yield* setup("plan")
      expect(yield* ask({ resources: ["open"] })).toBe("deny")
      yield* setMode("review")
      const seen = yield* reviewer("deny")
      expect(yield* ask({ resources: ["open"] })).toBe("deny")
      expect(seen).toEqual(["edit"])
    }),
  )

  it.effect("review asks a person without a reviewer, and refuses when nobody is there", () =>
    Effect.gen(function* () {
      yield* setup("review")
      expect(yield* ask({ resources: ["open"] })).toBe("ask")
      expect(yield* ask({ resources: ["open"] }).pipe(Effect.provideService(Permission.Unattended, []))).toBe("deny")
    }),
  )

  it.effect("the checks that never ask spend no review and do not count a held request as allowed", () =>
    Effect.gen(function* () {
      yield* setup("review")
      const seen = yield* reviewer()
      expect(yield* allows("edit", ["open"])).toBe(false)
      yield* Permission.Service.use((service) =>
        service.assertNotDenied({ sessionID: root, action: "edit", resources: ["open"] }),
      )
      expect(seen).toEqual([])
    }),
  )

  it.effect("auto-all does not answer what a managed rule asks, or what unattended rules deny", () =>
    Effect.gen(function* () {
      yield* setup("auto-all")
      expect(
        yield* ask().pipe(
          Effect.provideService(Permission.Unattended, [{ action: "edit", resource: "*", effect: "deny" }]),
        ),
      ).toBe("deny")
      yield* Config.Test.use((config) =>
        config.setEntries([
          new Document({
            type: "document",
            info: Schema.decodeUnknownSync(Info)({
              policies: [{ action: "experimental.tool.auto", resource: "edit:*", effect: "deny" }],
            }),
          }),
        ]),
      )
      expect(yield* ask()).toBe("ask")
    }),
  )

  it.effect("a tool of an MCP server is never low-risk, whatever its name", () =>
    Effect.gen(function* () {
      yield* setup("plan")
      expect(yield* ask({ action: "session_search", metadata: { mcp: "session" } })).toBe("deny")
      expect(yield* ask({ action: "code_graph", resources: ["refresh"] })).toBe("deny")
    }),
  )

  it.effect("subagent sessions follow the sessions above them, also after a change", () =>
    Effect.gen(function* () {
      yield* setup("plan")
      const child = Session.ID.make("ses_child")
      const grandchild = Session.ID.make("ses_grandchild")
      yield* session(child, root)
      yield* session(grandchild, child)
      yield* setMode("auto-all", grandchild)
      expect(yield* ask({ sessionID: grandchild })).toBe("deny")
      yield* setMode("auto-all")
      yield* setMode(null, grandchild)
      expect(yield* ask({ sessionID: grandchild })).toBe("allow")
      yield* setMode("review")
      yield* setMode("auto-all", grandchild)
      expect(yield* ask({ sessionID: grandchild })).toBe("ask")
    }),
  )
})

describe("a shell command of a read-only mode that no sandbox confines", () => {
  const unconfined = { action: "shell", resources: ["ls"], metadata: { read_only_unsandboxed: true } }
  const allowed: Permission.Ruleset = [{ action: "shell", resource: "*", effect: "allow" }]
  const permit = (rules: Permission.Ruleset) =>
    Agent.Service.use((agents) =>
      agents.transform((editor) =>
        editor.update(Agent.ID.make("test"), (agent) => {
          agent.permissions = [...rules]
        }),
      ),
    )

  for (const mode of ["manual", "auto", "auto-all", "review"] as const) {
    it.effect(`${mode}: is asked although the rules allow it`, () =>
      Effect.gen(function* () {
        yield* setup(mode)
        yield* permit(allowed)
        expect(yield* ask(unconfined)).toBe("ask")
        expect(yield* ask({ action: "shell", resources: ["ls"] })).not.toBe("deny")
      }),
    )
  }

  it.effect("stays refused by a deny rule and by the hard block", () =>
    Effect.gen(function* () {
      yield* setup("auto-all")
      yield* permit([...allowed, { action: "shell", resource: "ls", effect: "deny" }])
      expect(yield* ask(unconfined)).toBe("deny")
      expect(yield* ask({ ...unconfined, resources: ["rm -rf /"] })).toBe("deny")
    }),
  )

  it.effect("is refused with the reason and the way out where nobody can answer", () =>
    Effect.gen(function* () {
      yield* setup("auto-all")
      yield* permit(allowed)
      const service = yield* Permission.Service
      const error = yield* service
        .assert({ sessionID: root, ...unconfined })
        .pipe(Effect.provideService(Permission.Unattended, []), Effect.flip)
      expect(JSON.stringify(error)).toContain("Turn on the sandbox or use Build mode")
    }),
  )
})
