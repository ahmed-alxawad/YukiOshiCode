export * as AutomationShell from "./shell.js"

import type { Automation } from "@yukioshi/schema/automation"
import { Effect } from "effect"
import { Agent } from "../agent.js"
import { Config } from "../config.js"
import { Environment } from "../environment/index.js"
import { FileAccess } from "../file-access.js"
import { Location } from "../location.js"
import { Permission } from "../permission.js"
import { Plugin } from "../plugin/service.js"
import * as ShellBackend from "../shell-backend.js"
import * as ShellSandbox from "../shell-sandbox.js"
import type { SessionSchema } from "../session/schema.js"
import { Shell } from "../shell.js"
import { ShellPermissions } from "../shell/permissions.js"
import { ShellSelect } from "../shell/select.js"
import { Global } from "@yukioshi/util/global"
import { type Invocation, matchesAuthor } from "./author.js"

export const authorize = Effect.fnUntraced(function* (
  owner: SessionSchema.Info,
  name: string,
  trigger: Automation.Trigger,
  action: Automation.ShellAction,
  invocation?: Invocation,
) {
  if (invocation) yield* Plugin.awaitActivation
  const agents = yield* Agent.Service
  const agent = yield* agents.select(owner.agent)
  if (invocation && !matchesAuthor(owner, agent.info, invocation))
    return yield* Effect.fail("Use the session's current agent for the automation")
  const select = yield* ShellSelect.Service
  const environment = yield* Environment.Service
  const access = yield* FileAccess.Service
  const permission = yield* Permission.Service
  const program = yield* select.resolve({ priority: "compat" })
  const target = yield* access
    .resolve({
      path: ".",
      base: { absolute: owner.location.directory, environment },
      kind: "directory",
    })
    .pipe(Effect.mapError((error) => error.message))
  const requests = yield* ShellPermissions.requests(access, {
    command: action.command,
    program,
    target,
    once: true,
    policy: Effect.succeed(Permission.Policy.fromRules(agent.info?.permissions ?? [], owner.permissions ?? [])),
  }).pipe(Effect.mapError((error) => error.message))
  // No save patterns: approval applies only to the command stored in this automation.
  yield* Effect.forEach(
    requests,
    (request) =>
      permission.assert({
        ...request,
        ...(invocation ?? { sessionID: owner.id, agent: agent.id }),
        metadata: {
          ...("metadata" in request ? request.metadata : {}),
          automation: name,
          trigger,
          unattended: true,
          command: action.command,
        },
      }),
    { discard: true },
  )
})

// Approved once at creation (see authorize); runs intentionally don't recheck permissions. Pause or delete to stop future runs.
// The OS sandbox is not waived by that approval: each run takes the sandbox the shell tool would give the same command in this
// project, judged now. A sandbox that is required but cannot start stops the run, and the reason is the automation's result.
// There is no way out of the sandbox here: an automation has no outside_sandbox question to ask at run time.
export const start = Effect.fnUntraced(function* (
  owner: SessionSchema.Info,
  action: Automation.ShellAction,
  directory: string,
) {
  yield* Plugin.awaitActivation
  const shell = yield* Shell.Service
  const select = yield* ShellSelect.Service
  const config = yield* Config.Service
  const location = yield* Location.Service
  const program = yield* select.resolve({ priority: "compat" })
  // Mirrors ShellTool's sandboxFor: the same config documents, folders and backend check.
  const entries = yield* config.entries()
  const documents = entries.flatMap((entry) => (entry.type === "document" ? [entry] : []))
  const settings = ShellSandbox.fromDocuments(
    documents.map((entry) => ({ path: entry.path, sandbox: entry.info.sandbox })),
    Global.Path.config,
  )
  const backend = ShellBackend.fromDocuments(documents, Global.Path.config)
  const remote = ShellBackend.active(backend) !== undefined
  const state = yield* ShellSandbox.state(
    {
      directory: location.directory,
      worktree: location.project.directory,
      server: [Global.Path.state, Global.Path.config],
    },
    settings,
    remote,
  )
  if (state.kind === "unavailable")
    return yield* Effect.fail(new Error(`Not run: the sandbox could not start. ${state.reason}`))
  const info = yield* shell.create(
    {
      command: action.command,
      cwd: directory,
      shell: program,
      sandbox: state.kind === "on" ? state.profile : undefined,
      metadata: { sessionID: owner.id, ...(state.kind === "on" ? { sandboxed: true } : {}) },
    },
    (input) =>
      Effect.sync(() => {
        // Hooks can set the environment, but the stored command and its working directory are fixed.
        input.command = action.command
        input.cwd = directory
        input.shell = program
        input.timeout = 0
      }),
  )
  return shell.result(info).pipe(Effect.onInterrupt(() => shell.stop(info.id, "killed").pipe(Effect.ignore)))
})
