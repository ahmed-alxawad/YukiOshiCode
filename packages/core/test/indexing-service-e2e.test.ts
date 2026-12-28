import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdir, mkdtemp, rm, stat, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Indexing } from "@yukioshi/core/indexing/index"
import { Location } from "@yukioshi/core/location"
import { Project } from "@yukioshi/core/project"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Document, Info } from "@yukioshi/schema/config"
import { Global } from "@yukioshi/util/global"
import { Effect, Layer, Schema } from "effect"
import { FetchHttpClient } from "effect/http"

const DIMENSION = 8
const MODEL = "yuki-e2e-embed"

interface FakeServer {
  url: string
  requests: { model?: string; count: number }
  fail: boolean
  stop: () => void
}

// Fake Ollama embedding endpoint on loopback. Every input gets a deterministic vector.
const startEmbeddingServer = (): FakeServer => {
  const state: FakeServer = {
    url: "",
    requests: { count: 0 },
    fail: false,
    stop: () => undefined,
  }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      const url = new URL(request.url)
      if (request.method !== "POST" || url.pathname !== "/api/embed") return new Response("not found", { status: 404 })
      state.requests.count++
      const body = (await request.json()) as { model?: string; input?: string[] | string }
      state.requests.model = body.model
      const inputs = Array.isArray(body.input) ? body.input : [body.input ?? ""]
      // Only the scan's code chunks fail, so the engine can still open against the same server.
      if (state.fail && inputs.some((text) => text.includes("hello indexing")))
        return new Response("embedder unavailable", { status: 500 })
      const embeddings = inputs.map((text) => {
        const digest = createHash("sha256").update(text).digest()
        return Array.from({ length: DIMENSION }, (_, index) => (digest[index] ?? 0) / 255 + 0.01)
      })
      return Response.json({ embeddings })
    },
  })
  state.url = `http://127.0.0.1:${server.port}`
  state.stop = () => void server.stop(true)
  return state
}

const sleep = (ms: number) => Effect.promise(() => new Promise((resolve) => setTimeout(resolve, ms)))

const waitFor = <A>(read: Effect.Effect<A>, done: (value: A) => boolean, label: string) =>
  Effect.gen(function* () {
    for (let attempt = 0; attempt < 600; attempt++) {
      const value = yield* read
      if (done(value)) return value
      yield* sleep(50)
    }
    return yield* Effect.die(new Error(`timed out waiting for ${label}`))
  })

let root: string
let project: string
let dataDir: string
let server: FakeServer

beforeEach(async () => {
  root = await mkdtemp(path.join(process.env.TMPDIR ?? os.tmpdir(), "indexing-e2e-"))
  project = path.join(root, "my-project")
  dataDir = path.join(root, "data")
  await mkdir(path.join(project, "src"), { recursive: true })
  await writeFile(path.join(project, "src", "hello.ts"), "export function greet() {\n  return 'hello indexing'\n}\n")
  server = startEmbeddingServer()
})

afterEach(async () => {
  server.stop()
  await rm(root, { recursive: true, force: true })
})

// The same layout as the real app: config holds indexing with the fake server as the Ollama base URL.
const makeLayer = () => {
  const config = Schema.decodeUnknownSync(Info)({
    indexing: {
      enabled: true,
      provider: "ollama",
      model: MODEL,
      dimension: DIMENSION,
      vectorStore: "lancedb",
      searchMinScore: 0,
      searchMaxResults: 5,
      ollama: { baseUrl: server.url },
    },
  })
  const location = Location.Ref.make({ directory: AbsolutePath.make(project) })
  return Indexing.layer.pipe(
    Layer.provide(Config.testLayer([new Document({ type: "document", info: config })])),
    Layer.provide(Global.layerWith({ data: dataDir, config: path.join(root, "config") })),
    Layer.provide(Layer.succeed(Location.Service, Location.Service.of({
      directory: location.directory,
      workspaceID: location.workspaceID,
      project: { id: Project.ID.global, directory: AbsolutePath.make(project), canonical: AbsolutePath.make(project) },
      vcs: undefined,
    }))),
    // Only publish is used by the service (toasts); a no-op bus keeps the database out of this test.
    Layer.provide(Layer.succeed(Bus.Service, Bus.Service.of({ publish: () => Effect.void } as never))),
    Layer.provide(FetchHttpClient.layer),
  )
}

const locationInfo = () => ({
  directory: AbsolutePath.make(project),
  workspaceID: undefined,
  project: { id: Project.ID.global, directory: AbsolutePath.make(project), canonical: AbsolutePath.make(project) },
  vcs: undefined,
}) as unknown as Location.Info

// Mirrors the storage path rule in indexing/index.ts: <data>/indexing/<project>/<sha256(workspace)[0:16]>.
const storageDirFor = () => {
  const key = createHash("sha256").update(project).digest("hex").slice(0, 16)
  return path.join(dataDir, "indexing", Project.ID.global, key)
}

// Section 8 of the spec: <workspace basename>-<first 16 hex of sha256(workspace)> under <storageDir>/lancedb.
const legacyFolder = () => {
  const hash = createHash("sha256").update(project).digest("hex").slice(0, 16)
  return path.join(storageDirFor(), "lancedb", `${path.basename(project)}-${hash}`)
}

const exists = (target: string) =>
  stat(target).then(
    () => true,
    () => false,
  )

// LanceDB has no build for Macs with an Intel processor.
const storeTest = test.skipIf(process.platform === "darwin" && process.arch === "x64")

describe("Indexing service end to end", () => {
  test("standby before any search, with no request to the embedder", async () => {
    const program = Effect.gen(function* () {
      const indexing = yield* Indexing.Service
      const before = yield* indexing.status({ location: locationInfo() })
      expect(before.state).toBe("standby")
      expect(before.message).toContain("Not started yet")
      yield* sleep(100)
      const after = yield* indexing.status({ location: locationInfo() })
      expect(after.state).toBe("standby")
    })
    await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(makeLayer())))
    expect(server.requests.count).toBe(0)
  })

  storeTest("first search starts indexing, then returns the file", async () => {
    const program = Effect.gen(function* () {
      const indexing = yield* Indexing.Service
      const first = yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      expect(first.hits).toEqual([])
      yield* waitFor(
        indexing.status({ location: locationInfo() }),
        (status) => status.state === "indexed" || status.state === "error",
        "indexing to finish",
      ).pipe(Effect.tap((status) => Effect.sync(() => expect(status.state).toBe("indexed"))))
      const second = yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      expect(second.status.state).toBe("indexed")
      expect(second.hits.some((hit) => hit.path.endsWith("hello.ts"))).toBe(true)
    })
    await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(makeLayer())))
    expect(server.requests.count).toBeGreaterThan(0)
    expect(server.requests.model).toBe(MODEL)
  })

  storeTest("the legacy LanceDB folder from the old version is removed before the first build", async () => {
    const legacy = legacyFolder()
    await mkdir(legacy, { recursive: true })
    await writeFile(path.join(legacy, "old.lance"), "old data")
    expect(await exists(legacy)).toBe(true)

    const program = Effect.gen(function* () {
      const indexing = yield* Indexing.Service
      yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      yield* waitFor(
        indexing.status({ location: locationInfo() }),
        (status) => status.state === "indexed" || status.state === "error",
        "indexing to finish",
      )
    })
    await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(makeLayer())))
    expect(await exists(legacy)).toBe(false)
  })

  storeTest("a failing embedder leads to error, and a later search recovers", async () => {
    server.fail = true
    const program = Effect.gen(function* () {
      const indexing = yield* Indexing.Service
      yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      const failed = yield* waitFor(
        indexing.status({ location: locationInfo() }),
        (status) => status.state === "error",
        "error state",
      )
      expect(failed.state).toBe("error")

      server.fail = false
      yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      const recovered = yield* waitFor(
        indexing.status({ location: locationInfo() }),
        (status) => status.state === "indexed",
        "recovery to indexed",
      )
      expect(recovered.state).toBe("indexed")
      const result = yield* indexing.search({ location: locationInfo(), query: "greet", limit: 5 })
      expect(result.hits.some((hit) => hit.path.endsWith("hello.ts"))).toBe(true)
    })
    await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(makeLayer())))
  })
})
