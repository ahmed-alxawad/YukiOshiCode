import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { socketRoot } from "../fixture/tmpdir"
import path from "node:path"
import { Effect, Layer, Option } from "effect"
import { ensureAgentsDir, socketPath } from "@yukioshi/agents/socket"
import { startFakeBackend, type FakeBackend } from "@yukioshi/agents/testing"
import { Global } from "@yukioshi/util/global"
import { Bus } from "../../src/bus.js"
import { Config } from "../../src/config.js"
import { Location } from "../../src/location.js"
import { Program } from "../../src/background-agents/backend.js"
import { JobChanged } from "../../src/background-agents/events.js"
import * as listeners from "../../src/background-agents/listeners.js"
import { Service } from "../../src/background-agents/interface.js"
import { layer } from "../../src/background-agents/node.js"

// The followers run only while a listener of the job events is present: they start with a listener, stop when the last
// one leaves, and come back from the backend's own job list with the next listener.

const documentWith = (text: string) => {
  const parsed = Config.parseInline(text)
  if (Option.isNone(parsed)) throw new Error("bad test config")
  return parsed.value
}

type Published = { readonly kind: string; readonly job: string }

const enabledOnly = () => '{"background_agents":{"enabled":true}}'

function stubs(dataDir: string, published: Published[], program: Program, text: () => string = enabledOnly) {
  const location = { directory: dataDir, project: { id: "project-test", directory: dataDir } }
  return Layer.mergeAll(
    Layer.succeed(Config.Service, {
      entries: () => Effect.succeed([documentWith(text())]),
    } as never),
    Layer.succeed(Location.Service, location as never),
    Layer.succeed(Global.Service, { state: dataDir } as never),
    Layer.succeed(Bus.Service, {
      publish: (definition: unknown, data: Published) => {
        if ((definition as { type: string }).type === JobChanged.type) published.push(data)
        return Effect.succeed({} as never)
      },
    } as never),
    Layer.succeed(Program, program),
  )
}

const until = (condition: () => boolean) =>
  Effect.promise(async () => {
    const end = Date.now() + 5000
    while (!condition() && Date.now() < end) await new Promise((resolve) => setTimeout(resolve, 20))
  })

const jobRecord = (cwd: string, state: string, lastSeq: number) => ({
  id: "job-1",
  client_id: null,
  title: null,
  agent: "claude",
  model: null,
  state,
  cwd,
  worktree: null,
  parent: null,
  native_session_id: null,
  created: 1,
  updated: 1,
  last_seq: lastSeq,
  requests: [],
})

describe("followers of job events", () => {
  let dataDir = ""
  let backend: FakeBackend | undefined
  beforeEach(() => {
    dataDir = mkdtempSync(path.join(socketRoot(), "yukioshi-followers-"))
  })
  afterEach(async () => {
    await backend?.close()
    backend = undefined
    rmSync(dataDir, { recursive: true, force: true })
  })

  test("follow with a listener, stop when the last one leaves, come back with the next", async () => {
    await ensureAgentsDir(dataDir)
    let state = "working"
    backend = await startFakeBackend({
      socket: socketPath(dataDir),
      handlers: {
        "job.start": () => jobRecord(dataDir, "working", 0),
        "job.get": () => jobRecord(dataDir, state, 0),
        "job.list": () => [jobRecord(dataDir, state, 0)],
        "job.result": () => ({ text: "finished" }),
      },
    })
    const fake = backend
    const published: Published[] = []
    const program: Program = { embedded: { file: "unused", sha256: "", version: "test" }, dataDir }
    const subscribes = () => fake.calls.filter((call) => call.method === "events.subscribe").length

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const service = yield* Service
          // No listener: the job starts and nothing follows it.
          yield* service.start({ prompt: "fix the tests", agent: "claude" }, { access: "read_only", rules: [] })
          yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 200)))
          expect(subscribes()).toBe(0)

          // The first listener: the job is followed and a state change is published.
          yield* Effect.scoped(
            Effect.gen(function* () {
              yield* listeners.listen
              yield* until(() => subscribes() === 1)
              state = "waiting"
              fake.emit({ seq: 1, job: "job-1", time: 1, type: "state", state: "waiting" } as never)
              yield* until(() => published.some((item) => item.kind === "job.state"))
            }),
          )
          const seen = published.length
          expect(seen).toBeGreaterThan(0)

          // The listener has left: a change after it is not followed or published.
          state = "working"
          fake.emit({ seq: 2, job: "job-1", time: 2, type: "state", state: "working" } as never)
          yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 300)))
          expect(published.length).toBe(seen)
          expect(subscribes()).toBe(1)

          // The next listener: the job the backend still runs is picked up again and its end is published.
          yield* Effect.scoped(
            Effect.gen(function* () {
              yield* listeners.listen
              yield* until(() => subscribes() === 2)
              state = "done"
              fake.emit({ seq: 3, job: "job-1", time: 3, type: "state", state: "done" } as never)
              yield* until(() => published.some((item) => item.kind === "job.finished"))
            }),
          )
          expect(published.some((item) => item.kind === "job.finished")).toBe(true)
        }).pipe(Effect.provide(layer.pipe(Layer.provide(stubs(dataDir, published, program))))),
      ),
    )
    expect(listeners.listeners()).toBe(0)
    // No follower left after the app closed: a new event reaches nothing.
    const after = published.length
    fake.emit({ seq: 4, job: "job-1", time: 4, type: "state", state: "failed" } as never)
    await new Promise((resolve) => setTimeout(resolve, 200))
    expect(published.length).toBe(after)
  })

  test("a reconnect of the follower reads the user's settings as they are now, not those of the first connect", async () => {
    await ensureAgentsDir(dataDir)
    // The backend reports and keeps what settings.apply sets (the fake merges each call into this).
    const safety: Record<string, unknown> = { agent_sandbox: "on", allow_hosts: [], env_keep: {}, programs: {}, max_running: 8, keep_running: false }
    let document = '{"background_agents":{"enabled":true,"sandbox":false}}'
    backend = await startFakeBackend({
      socket: socketPath(dataDir),
      safety,
      handlers: {
        "settings.apply": (params: unknown) => Object.assign(safety, params),
        "job.list": () => [],
      },
    })
    const fake = backend
    const published: Published[] = []
    const program: Program = { embedded: { file: "unused", sha256: "", version: "test" }, dataDir }
    const applied = () => fake.calls.filter((call) => call.method === "settings.apply").map((call) => call.params as { agent_sandbox: string })

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          yield* Effect.scoped(
            Effect.gen(function* () {
              yield* listeners.listen
              yield* until(() => applied().length === 1)
            }),
          )
          expect(applied().map((params) => params.agent_sandbox)).toEqual(["off"])
          // The user turns the sandbox back on: the next connection of the follower must send it, not the first value.
          document = enabledOnly()
          fake.dropConnections()
          yield* Effect.scoped(
            Effect.gen(function* () {
              yield* listeners.listen
              yield* until(() => applied().length === 2)
            }),
          )
          expect(applied().map((params) => params.agent_sandbox)).toEqual(["off", "on"])
        }).pipe(Effect.provide(layer.pipe(Layer.provide(stubs(dataDir, published, program, () => document))))),
      ),
    )
  })
})
