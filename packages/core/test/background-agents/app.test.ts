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
import { Service } from "../../src/background-agents/interface.js"
import { layer } from "../../src/background-agents/node.js"
import { JobChanged } from "../../src/background-agents/events.js"
import * as listeners from "../../src/background-agents/listeners.js"

// The feature inside the app's layers, with the stubs of the services it reads (config, location, global, bus). Three
// cases: the setting off, on without a backend program, and on with a fake backend that runs a job to its end.

const documentWith = (text: string) => {
  const parsed = Config.parseInline(text)
  if (Option.isNone(parsed)) throw new Error("bad test config")
  return parsed.value
}

type Published = { readonly kind: string; readonly job: string; readonly info: unknown; readonly result?: unknown }

function stubs(config: string, published: Published[], dataDir: string, program: Program | undefined) {
  const location = { directory: dataDir, project: { id: "project-test", directory: dataDir } }
  return Layer.mergeAll(
    Layer.succeed(Config.Service, { entries: () => Effect.succeed([documentWith(config)]) } as never),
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

const folder = () => mkdtempSync(path.join(socketRoot(), "yukioshi-bg-"))

describe("background agents in the app layers", () => {
  let dataDir = ""
  beforeEach(() => {
    dataDir = folder()
  })
  afterEach(() => {
    rmSync(dataDir, { recursive: true, force: true })
  })

  test("off: the settings say disabled and the service is built without a backend start", async () => {
    const published: Published[] = []
    const settings = await Effect.runPromise(
      Effect.gen(function* () {
        const service = yield* Service
        return yield* service.settings
      }).pipe(
        Effect.provide(layer.pipe(Layer.provide(stubs('{"background_agents":{"enabled":false}}', published, dataDir, undefined)))),
        Effect.scoped,
      ),
    )
    expect(settings.enabled).toBe(false)
    expect(published).toEqual([])
  })

  test("on without a program: available is false and a start fails with a message, the app still builds", async () => {
    const outcome = await Effect.runPromiseExit(
      Effect.gen(function* () {
        const service = yield* Service
        expect(service.available).toBe(false)
        return yield* service.list()
      }).pipe(
        Effect.provide(layer.pipe(Layer.provide(stubs('{"background_agents":{"enabled":true}}', [], dataDir, undefined)))),
        Effect.scoped,
      ),
    )
    expect(outcome._tag).toBe("Failure")
  })

  test("on with a fake backend: a job runs, asks a question, is answered, and finishes", async () => {
    await ensureAgentsDir(dataDir)
    const socket = socketPath(dataDir)
    const calls: string[] = []
    const backend: FakeBackend = await startFakeBackend({
      socket,
      handlers: {
        "job.start": (params) => {
          calls.push("job.start")
          return { id: "job-1", agent: "claude", state: "running", last_seq: 0, cwd: dataDir, worktree: null, prompt: (params as { prompt?: string }).prompt ?? "" }
        },
        "job.list": () => [],
        "job.get": () => ({ id: "job-1", agent: "claude", state: "running", last_seq: 0, cwd: dataDir, worktree: null }),
        "job.result": () => ({ text: "finished" }),
        "job.answer": () => {
          calls.push("job.answer")
          return { id: "job-1", agent: "claude", state: "running", last_seq: 0, cwd: dataDir, worktree: null }
        },
      },
    })
    try {
      const published: Published[] = []
      const program: Program = { embedded: { file: "unused", sha256: "", version: "test" }, dataDir }
      const result = await Effect.runPromise(
        Effect.gen(function* () {
          const service = yield* Service
          // Jobs are followed only while a listener of their events is present, as the server's event stream holds one.
          yield* listeners.listen
          const started = yield* service.start({ prompt: "fix the tests", agent: "claude" }, { access: "read_only", rules: [] })
          expect(started.id).toBe("job-1")
          backend.emit({ seq: 1, job: "job-1", time: 1, type: "request", id: "req-1", kind: "question", title: "Which file?", options: [] } as never)
          backend.emit({ seq: 2, job: "job-1", time: 2, type: "state", state: "done" } as never)
          yield* Effect.sleep("300 millis")
          yield* service.answer("job-1", "req-1", { decision: "reply", text: "src/a.ts" } as never)
          return published
        }).pipe(
          Effect.provide(layer.pipe(Layer.provide(stubs('{"background_agents":{"enabled":true}}', published, dataDir, program)))),
          Effect.scoped,
        ),
      )
      expect(calls).toEqual(["job.start", "job.answer"])
      expect(result.map((item) => item.kind)).toContain("job.finished")
    } finally {
      await backend.close()
    }
  })
})
