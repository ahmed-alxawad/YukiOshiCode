import { describe, expect } from "bun:test"
import { Agent } from "@yukioshi/core/agent"
import { Database } from "@yukioshi/core/database/database"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHost } from "@yukioshi/core/plugin/host"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionInbox } from "@yukioshi/core/session/inbox"
import { Tool } from "@yukioshi/core/tool"
import { AutomationTools } from "@yukioshi/core/tool/plugin/automation"
import { CrossSessionTools } from "@yukioshi/core/tool/plugin/cross-session"
import { YukiOshiTools } from "@yukioshi/core/tool/plugin/yukioshi"
import { SessionInterruptTool } from "@yukioshi/core/tool/plugin/session-interrupt"
import { Effect, Layer } from "effect"
import fs from "fs"
import os from "os"
import path from "path"
import { testEffect } from "./lib/effect"
import { executeTool, toolIdentity } from "./lib/tool"
import { makePluginTestLayer } from "./plugin/fixture"

// The refusal itself is covered in permission-ceiling.test.ts; here every way out has to ask for it and obey it.
const REFUSED = "Plan mode refused: this session may not start or steer work outside itself."
const asked: Array<Session.ID | undefined> = []
const permission = Layer.mock(Permission.Service, {
  close: Effect.void,
  nested: () => Effect.void,
  assert: () => Effect.void,
  outside: (input) => Effect.sync(() => (asked.push(input.target), REFUSED)),
})

const ref = Location.Ref.make({ directory: AbsolutePath.make(fs.mkdtempSync(path.join(os.tmpdir(), "outside-"))) })

const it = testEffect(
  makePluginTestLayer(permission, undefined, [SessionExecution.node.replace(SessionExecution.noopLayer)]),
)

const setup = Effect.gen(function* () {
  const agents = yield* Agent.Service
  const sessions = yield* Session.Service
  const registry = yield* Tool.Service
  const host = yield* PluginHost.make(yield* Plugin.Service, "test")
  yield* CrossSessionTools.Plugin.effect(host)
  yield* SessionInterruptTool.Plugin.effect(host)
  yield* YukiOshiTools.Plugin.effect(host)
  yield* AutomationTools.Plugin.effect(host)
  yield* agents.transform((editor) => editor.update(Agent.defaultID, (agent) => void (agent.mode = "primary")))
  const caller = yield* sessions.create({ location: ref })
  const other = yield* sessions.create({ location: ref, title: "other" })
  asked.length = 0
  const run = (code: string) =>
    executeTool(registry, {
      sessionID: caller.id,
      ...toolIdentity,
      call: {
        type: "tool-call",
        id: "call-outside",
        name: "execute",
        input: { code: `try { return await ${code} } catch (error) { return error.message }` },
      },
    }).pipe(
      Effect.map((result) => (result.content ?? []).map((part) => (part.type === "text" ? part.text : "")).join("")),
    )
  return { sessions, other, run }
})

describe("ways out of a session under a read-only mode", () => {
  it.effect("create", () =>
    Effect.gen(function* () {
      const { sessions, run } = yield* setup
      const before = (yield* sessions.list({})).data.length
      expect(yield* run(`tools.yukioshi.session.create({ prompt: "hi" })`)).toContain(REFUSED)
      expect((yield* sessions.list({})).data).toHaveLength(before)
    }),
  )

  it.effect("prompt", () =>
    Effect.gen(function* () {
      const { other, run } = yield* setup
      const db = (yield* Database.Service).db
      expect(yield* run(`tools.yukioshi.session.prompt({ sessionID: "${other.id}", text: "hi" })`)).toContain(REFUSED)
      expect(yield* SessionInbox.list(db, other.id)).toEqual([])
      expect(asked).toEqual([other.id])
    }),
  )

  for (const [name, code] of [
    ["interrupt", (id: string) => `tools.yukioshi.session.interrupt({ sessionID: "${id}" })`],
    ["rename", (id: string) => `tools.yukioshi.session.rename({ sessionID: "${id}", title: "changed" })`],
    ["move", (id: string) => `tools.yukioshi.session.move({ sessionID: "${id}", directory: "." })`],
  ] as const) {
    it.effect(name, () =>
      Effect.gen(function* () {
        const { sessions, other, run } = yield* setup
        expect(yield* run(code(other.id))).toContain(REFUSED)
        expect((yield* sessions.get(other.id)).title).toBe("other")
        expect(asked).toEqual([other.id])
      }),
    )
  }

  for (const [name, code] of [
    [
      "schedule: create",
      `tools.automation.create({ name: "x", trigger: { type: "every", every: "1h" }, action: { type: "prompt", prompt: "hi" } })`,
    ],
    ["schedule: update", `tools.automation.update({ id: "aut_missing", name: "y" })`],
    ["schedule: pause", `tools.automation.pause({ id: "aut_missing" })`],
    ["schedule: resume", `tools.automation.resume({ id: "aut_missing" })`],
    ["schedule: delete", `tools.automation.delete({ id: "aut_missing" })`],
  ] as const) {
    it.effect(name, () =>
      Effect.gen(function* () {
        const { run } = yield* setup
        expect(yield* run(code)).toContain(REFUSED)
      }),
    )
  }
})
