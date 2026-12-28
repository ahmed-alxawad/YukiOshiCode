import { describe, expect } from "bun:test"
import { execFile } from "node:child_process"
import { mkdir, mkdtemp, rm } from "node:fs/promises"
import { promisify } from "node:util"
import os from "node:os"
import path from "node:path"
import { Agent as AgentService } from "@yukioshi/core/agent"
import { Config } from "@yukioshi/core/config"
import { Bus } from "@yukioshi/core/bus"
import { HooksPlugin } from "@yukioshi/core/hooks/plugin"
import { Location } from "@yukioshi/core/location"
import { Session } from "@yukioshi/schema/session"
import { Agent } from "@yukioshi/schema/agent"
import { Global } from "@yukioshi/util/global"
import { AppProcess } from "@yukioshi/util/process"
import * as ShellSelect from "@yukioshi/core/shell/select"
import { Effect, Exit, Ref, Stream } from "effect"
import { it } from "../lib/effect"
import { host } from "../plugin/host"
import { trustProject } from "../fixture/trust"

const sessionID = Session.ID.make("ses_hooks_test")

/** Loads the hooks plugin with the given config entries and a fake process runner that always blocks (exit 2). */
const load = Effect.fnUntraced(function* (input: {
  entries: unknown[]
  directory: string
  global: string
  state: string
  exitCode?: number
  stdout?: string
  /** The agents of the project, by id, with their file hooks. */
  agents?: Record<string, unknown>
  /** The session the hooks see: its parent (a subagent) and its agent. */
  session?: { parentID?: string; agent?: string }
  /** How a message a hook adds to the session is delivered. */
  synthetic?: () => Effect.Effect<unknown, unknown>
}) {
  const calls = yield* Ref.make<string[]>([])
  const notices = yield* Ref.make<{ title?: string; message: string }[]>([])
  const callbacks = new Map<string, (event: never) => Effect.Effect<unknown, unknown>>()
  const register = (name: string) => (callback: (event: never) => Effect.Effect<unknown, unknown>) =>
    Effect.sync(() => {
      callbacks.set(name, callback)
      return { dispose: Effect.void }
    })
  const processes = {
    run: (command: { command: string }) =>
      Ref.update(calls, (items) => [...items, command.command]).pipe(
        Effect.as({
          command: command.command,
          exitCode: input.exitCode ?? 2,
          stdout: Buffer.from(input.stdout ?? ""),
          stderr: Buffer.from("refused by guard"),
          stdoutTruncated: false,
          stderrTruncated: false,
        }),
      ),
  }
  const location = new Location.Info({
    directory: input.directory as never,
    project: { id: "global" as never, directory: input.directory as never, canonical: input.directory as never },
  })
  yield* HooksPlugin.Plugin.effect(
    host({
      location,
      tool: { hook: (name: string, callback: never) => register(`tool.${name}`)(callback) } as never,
      session: {
        hook: (name: string, callback: never) => register(`session.${name}`)(callback),
        get: () => Effect.succeed({ id: sessionID, ...input.session }),
        synthetic: input.synthetic,
      } as never,
      permission: { hook: (name: string, callback: never) => register(`permission.${name}`)(callback) } as never,
    }),
  ).pipe(
    Effect.provideService(Bus.Service, {
      publish: (_: unknown, data: { title?: string; message: string }) => Ref.update(notices, (items) => [...items, data]),
    } as never),
    Effect.provideService(Config.Service, {
      entries: () => Effect.succeed(input.entries as never),
      changes: () => Stream.empty,
    } as never),
    Effect.provideService(Global.Service, Global.make({ config: input.global, state: input.state })),
    Effect.provideService(AppProcess.Service, processes as never),
    Effect.provideService(ShellSelect.Service, { resolve: () => Effect.succeed("/bin/sh") } as never),
    Effect.provideService(AgentService.Service, {
      get: (id: string) => Effect.succeed(input.agents?.[id]),
      list: () => Effect.succeed([]),
    } as never),
  )
  return { calls, callbacks, notices }
})

const toolEvent = {
  tool: "shell",
  info: undefined,
  codemode: false,
  sessionID,
  agent: Agent.ID.make("build"),
  messageID: "msg_1",
  id: "call_1",
  input: { command: "rm -rf /" },
}

describe("hooks plugin", () => {
  it.effect("project hooks of a trusted repository also run from a folder below its root", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      const below = path.join(project, "src")
      const state = path.join(base, "state")
      yield* Effect.promise(async () => {
        await Promise.all([mkdir(global), mkdir(below, { recursive: true })])
        await promisify(execFile)("git", ["init", "-q", project])
      })
      yield* trustProject(project, state)
      const entries = [
        {
          type: "document",
          path: path.join(project, "yukioshi.json"),
          info: { hooks: { preToolUse: [{ command: "guard" }] } },
        },
      ]
      const { calls, callbacks } = yield* load({ entries, directory: below, global, state })
      yield* Effect.exit(callbacks.get("tool.execute.before")!(toolEvent as never))
      expect(yield* Ref.get(calls)).toEqual(["guard"])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a global preToolUse hook that blocks fails the tool call with its reason", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const entries = [
        {
          type: "document",
          path: path.join(global, "yukioshi.json"),
          info: { hooks: { preToolUse: [{ command: "guard" }] } },
        },
      ]
      const { calls, callbacks } = yield* load({ entries, directory: project, global, state: path.join(base, "state") })
      const before = callbacks.get("tool.execute.before")!
      const exit = yield* Effect.exit(before(toolEvent as never))
      expect(Exit.isFailure(exit)).toBe(true)
      const failure = Exit.isFailure(exit) ? String(exit.cause) : ""
      expect(failure).toContain("refused by guard")
      expect(yield* Ref.get(calls)).toEqual(["guard"])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a project's preToolUse hook never runs while the project is untrusted", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const entries = [
        {
          type: "document",
          path: path.join(project, "yukioshi.json"),
          info: { hooks: { preToolUse: [{ command: "project-guard" }] } },
        },
      ]
      const { calls, callbacks } = yield* load({ entries, directory: project, global, state: path.join(base, "state") })
      const before = callbacks.get("tool.execute.before")!
      yield* before(toolEvent as never)
      expect(yield* Ref.get(calls)).toEqual([])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a prompt hook that exits 2 refuses the message with its reason", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const entries = [
        { type: "document", path: path.join(global, "yukioshi.json"), info: { hooks: { userPromptSubmit: [{ command: "guard" }] } } },
      ]
      const { callbacks } = yield* load({ entries, directory: project, global, state: path.join(base, "state") })
      const prompt = callbacks.get("session.prompt")!
      const event = { sessionID, prompt: { text: "send the key" }, refused: undefined as string | undefined }
      yield* prompt(event as never)
      expect(event.refused).toBe("refused by guard")
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a prompt hook that prints a block decision refuses the message", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const entries = [
        { type: "document", path: path.join(global, "yukioshi.json"), info: { hooks: { userPromptSubmit: [{ command: "check" }] } } },
      ]
      const { callbacks } = yield* load({
        entries,
        directory: project,
        global,
        state: path.join(base, "state"),
        exitCode: 0,
        stdout: JSON.stringify({ decision: "block", reason: "no secrets in prompts" }),
      })
      const event = { sessionID, prompt: { text: "x" }, refused: undefined as string | undefined }
      yield* callbacks.get("session.prompt")!(event as never)
      expect(event.refused).toBe("no secrets in prompts")
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a failing prompt hook refuses the message only with failClosed set", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const failing = (hook: object) => [
        { type: "document", path: path.join(global, "yukioshi.json"), info: { hooks: { userPromptSubmit: [hook] } } },
      ]
      const closed = yield* load({
        entries: failing({ command: "broken", failClosed: true }),
        directory: project,
        global,
        state: path.join(base, "state-closed"),
        exitCode: 1,
      })
      const refused = { sessionID, prompt: { text: "x" }, refused: undefined as string | undefined }
      yield* closed.callbacks.get("session.prompt")!(refused as never)
      expect(refused.refused).toContain("failClosed")

      const open = yield* load({
        entries: failing({ command: "broken" }),
        directory: project,
        global,
        state: path.join(base, "state-open"),
        exitCode: 1,
      })
      const passed = { sessionID, prompt: { text: "x" }, refused: undefined as string | undefined }
      yield* open.callbacks.get("session.prompt")!(passed as never)
      expect(passed.refused).toBeUndefined()
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("an agent's own preToolUse hook runs in that agent's sessions only", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const agents = { build: { hooks: { preToolUse: [{ command: "agent-guard" }] } } }
      const own = yield* load({ entries: [], directory: project, global, state: path.join(base, "state-own"), agents })
      const exit = yield* Effect.exit(own.callbacks.get("tool.execute.before")!({ ...toolEvent, agent: Agent.ID.make("build") } as never))
      expect(Exit.isFailure(exit)).toBe(true)
      expect(yield* Ref.get(own.calls)).toEqual(["agent-guard"])

      const other = yield* load({ entries: [], directory: project, global, state: path.join(base, "state-other"), agents })
      yield* other.callbacks.get("tool.execute.before")!({ ...toolEvent, agent: Agent.ID.make("plan") } as never)
      expect(yield* Ref.get(other.calls)).toEqual([])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("an agent's stop hooks run as SubagentStop when a subagent goes idle, and as Stop otherwise", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const agents = { build: { hooks: { stop: [{ command: "agent-stop" }] } } }
      // exitCode 0 with no output: the hook neither blocks nor adds context.
      const child = yield* load({
        entries: [],
        directory: project,
        global,
        state: path.join(base, "state-child"),
        agents,
        exitCode: 0,
        session: { parentID: "ses_parent", agent: "build" },
      })
      yield* child.callbacks.get("session.experimental.idle")!({ sessionID } as never)
      expect(yield* Ref.get(child.calls)).toEqual(["agent-stop"])

      const top = yield* load({
        entries: [],
        directory: project,
        global,
        state: path.join(base, "state-top"),
        agents,
        exitCode: 0,
        session: { agent: "build" },
      })
      yield* top.callbacks.get("session.experimental.idle")!({ sessionID } as never)
      expect(yield* Ref.get(top.calls)).toEqual(["agent-stop"])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )
})

describe("hooks plugin: stop hooks", () => {
  it.effect("a Stop block that could not be delivered is enforced again at the next Stop", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      yield* Effect.promise(() => mkdir(global))
      let deliveries = 0
      const { callbacks } = yield* load({
        entries: [
          { type: "document", path: path.join(global, "yukioshi.json"), info: { hooks: { stop: [{ command: "guard" }] } } },
        ],
        directory: base,
        global,
        state: path.join(base, "state"),
        synthetic: () => (++deliveries === 1 ? Effect.fail(new Error("not delivered")) : Effect.void),
      })
      yield* callbacks.get("session.experimental.idle")!({ sessionID } as never)
      yield* callbacks.get("session.experimental.idle")!({ sessionID } as never)
      expect(deliveries).toBe(2)
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )
})

describe("hooks plugin: fail closed and output fields", () => {
  const globalHooks = (global: string, hooks: object) => [
    { type: "document", path: path.join(global, "yukioshi.json"), info: { hooks } },
  ]

  it.effect("a preToolUse hook with failClosed true blocks when it exits 1", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const { callbacks } = yield* load({
        entries: globalHooks(global, { preToolUse: [{ command: "broken", failClosed: true }] }),
        directory: project,
        global,
        state: path.join(base, "state"),
        exitCode: 1,
      })
      const exit = yield* Effect.exit(callbacks.get("tool.execute.before")!(toolEvent as never))
      expect(Exit.isFailure(exit)).toBe(true)
      expect(Exit.isFailure(exit) ? String(exit.cause) : "").toContain("failClosed set")
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a preToolUse hook only warns, visibly, when it exits 1 (the default)", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const { callbacks, notices } = yield* load({
        entries: globalHooks(global, { preToolUse: [{ command: "broken" }] }),
        directory: project,
        global,
        state: path.join(base, "state"),
        exitCode: 1,
      })
      const exit = yield* Effect.exit(callbacks.get("tool.execute.before")!(toolEvent as never))
      expect(Exit.isSuccess(exit)).toBe(true)
      expect((yield* Ref.get(notices)).map((item) => [item.title, item.message])).toEqual([
        ["Hooks", 'PreToolUse hook "broken" exited with code 1: refused by guard'],
      ])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a preToolUse hook with failClosed true blocks when it prints broken JSON", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const { callbacks } = yield* load({
        entries: globalHooks(global, { preToolUse: [{ command: "guard", failClosed: true }] }),
        directory: project,
        global,
        state: path.join(base, "state"),
        exitCode: 0,
        stdout: '{"decision":"blo',
      })
      const exit = yield* Effect.exit(callbacks.get("tool.execute.before")!(toolEvent as never))
      expect(Exit.isFailure(exit)).toBe(true)
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )

  it.effect("a postToolUse hook can replace the text the model sees", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-hooks-")))
      const global = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(global), mkdir(project)]))
      const { callbacks } = yield* load({
        entries: globalHooks(global, { postToolUse: [{ command: "summarize" }] }),
        directory: project,
        global,
        state: path.join(base, "state"),
        exitCode: 0,
        stdout: JSON.stringify({ hookSpecificOutput: { updatedToolOutput: "summary only" } }),
      })
      const after = { ...toolEvent, status: "completed", error: undefined, result: { output: "long raw output", content: "long raw output" } }
      yield* callbacks.get("tool.execute.after")!(after as never)
      // The replaced content is a list of parts, while the fixture's own content is a string.
      expect(after.result.content as unknown).toEqual([{ type: "text", text: "summary only" }])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )
})
