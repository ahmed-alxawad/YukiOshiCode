import { PermissionV1 } from "@yukioshi/core/v1/permission"
import { describe, expect, test } from "bun:test"
import { Cause, Effect, Exit, Fiber, Layer } from "effect"
import { EventV2Bridge } from "../../src/event-v2-bridge"
import { CrossSpawnSpawner } from "@yukioshi/core/cross-spawn-spawner"
import { Permission } from "../../src/permission"
import { InstanceBootstrap } from "../../src/project/bootstrap"
import { InstanceStore } from "../../src/project/instance-store"
import { testEffect } from "../lib/effect"
import { SessionID } from "../../src/session/schema"
import { MandatoryPermission } from "@yukioshi/core/permission/mandatory"
import { Global } from "@yukioshi/core/global"
import { Config } from "../../src/config/config"
import path from "path"
import fs from "fs/promises"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/core/effect/layer-node"

const noopBootstrap = Layer.succeed(InstanceBootstrap.Service, InstanceBootstrap.Service.of({ run: Effect.void }))
const env = AppNodeBuilder.build(
  LayerNode.group([Permission.node, Config.node, EventV2Bridge.node, CrossSpawnSpawner.node, InstanceStore.node]),
  [[InstanceStore.bootstrapNode, noopBootstrap]],
)
const it = testEffect(env)

// Decision: leaving the sandbox is a permission of its own that always asks the user, unless their own
// global config has a rule for exactly this permission.
type AskInput = Parameters<Permission.Interface["ask"]>[0]

const escape = (sessionID: SessionID, ruleset: AskInput["ruleset"], command = "git push") => ({
  sessionID,
  permission: MandatoryPermission.SANDBOX_ESCAPE,
  patterns: [command],
  metadata: { command, reason: "needs the SSH key" },
  always: [],
  ruleset,
})

const waitForPending = (permission: Permission.Interface, sessionID: string) =>
  Effect.gen(function* () {
    const deadline = Date.now() + 2_000
    for (;;) {
      const pending = yield* permission.list()
      const mine = pending.filter((request) => request.sessionID === sessionID)
      if (mine.length > 0 || Date.now() > deadline) return mine
      yield* Effect.sleep(10)
    }
  })

// Whether the ask reached a person. The pending ask is rejected so that the fiber finishes.
const reachesAPerson = (input: AskInput) =>
  Effect.gen(function* () {
    const permission = yield* Permission.Service
    const fiber = yield* permission.ask(input).pipe(Effect.exit, Effect.forkScoped)
    const mine = yield* waitForPending(permission, input.sessionID)
    if (mine.length === 0) {
      yield* Fiber.interrupt(fiber)
      return false
    }
    yield* permission.reply({ requestID: mine[0]!.id, reply: "reject" })
    yield* Fiber.join(fiber)
    return true
  })

const ALLOW_ALL: AskInput["ruleset"] = [
  { permission: "*", pattern: "*", action: "allow" },
  // As a project or an agent definition would add it.
  { permission: "unsandboxed", pattern: "*", action: "allow" },
]

it.instance(
  "asks although every rule allows it, in auto-all mode and with a reviewer that allows",
  () =>
    Effect.gen(function* () {
      const permission = yield* Permission.Service
      for (const mode of ["manual", "auto", "auto-all", "review"] as const) {
        const sessionID = SessionID.make(`ses_escape_${mode.replace("-", "_")}`)
        yield* permission.setMode(sessionID, mode)
        yield* permission.setReviewer(() => Effect.succeed({ verdict: "allow" as const, reason: "fine" }))
        expect({ mode, asked: yield* reachesAPerson(escape(sessionID, ALLOW_ALL)) }).toEqual({ mode, asked: true })
      }
      yield* permission.setReviewer(undefined)
    }),
  { git: true },
)

it.instance(
  "a deny rule and plan mode refuse it",
  () =>
    Effect.gen(function* () {
      const permission = yield* Permission.Service
      const denied = yield* permission
        .ask(escape(SessionID.make("ses_escape_deny"), [{ permission: "*", pattern: "*", action: "deny" }]))
        .pipe(Effect.exit)
      expect(Exit.isFailure(denied) && Cause.squash(denied.cause)).toBeInstanceOf(PermissionV1.DeniedError)
      const planned = SessionID.make("ses_escape_plan")
      yield* permission.setMode(planned, "plan")
      expect(Exit.isFailure(yield* permission.ask(escape(planned, ALLOW_ALL)).pipe(Effect.exit))).toBe(true)
    }),
  { git: true },
)

it.instance(
  "a rule for exactly this permission in the global config allows the commands it matches",
  () =>
    Effect.gen(function* () {
      const file = path.join(Global.Path.config, "yukioshi.json")
      const config = yield* Config.Service
      yield* Effect.promise(async () => {
        await fs.mkdir(Global.Path.config, { recursive: true })
        await fs.writeFile(file, JSON.stringify({ permission: { "*": "allow", unsandboxed: { "git push*": "allow" } } }))
      })
      yield* config.invalidate()
      yield* Effect.addFinalizer(() =>
        Effect.promise(() => fs.rm(file, { force: true })).pipe(Effect.andThen(config.invalidate())),
      )
      expect(yield* reachesAPerson(escape(SessionID.make("ses_escape_own"), []))).toBe(false)
      expect(yield* reachesAPerson(escape(SessionID.make("ses_escape_other"), [], "rm -rf x"))).toBe(true)
    }),
  { git: true },
)

describe("unattended runs", () => {
  test("treat the ask as one only a person may answer, and say why it was refused", () => {
    const request = escape(SessionID.make("ses_escape_unattended"), [])
    expect(MandatoryPermission.isMandatory(request)).toBe(true)
    expect(MandatoryPermission.refusalText(request)).toContain("no one to approve")
  })
})
