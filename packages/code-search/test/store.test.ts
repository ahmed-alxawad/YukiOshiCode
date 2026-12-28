import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { openLanceStore } from "../src/store/lancedb.ts"
import { openQdrantStore } from "../src/store/qdrant.ts"
import type { StoredChunk, VectorStore } from "../src/types.ts"

const DIM = 3

function chunk(path: string, startLine: number, vector: number[], text = `${path}:${startLine}`): StoredChunk {
  return { path, startLine, endLine: startLine + 1, text, vector }
}

describe("LanceDB store", () => {
  let directory: string

  beforeEach(async () => {
    directory = await mkdtemp(join(process.env.TMPDIR ?? tmpdir(), "store-lance-"))
  })

  afterEach(async () => {
    await rm(directory, { recursive: true, force: true })
  })

  const open = (model = "m1", dimension = DIM) =>
    openLanceStore({ directory: join(directory, "db"), dimension, model })

  test("rebuilds after a damaged manifest instead of failing to open", async () => {
    const first = await open()
    await first.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await first.close()
    await writeFile(join(directory, "db", "manifest.json"), "")

    const second = await open()

    expect((await second.fileHashes()).size).toBe(0)
    expect(await second.search([1, 0, 0], { limit: 5, minScore: 0 })).toEqual([])
    await second.close()
  })

  test("searches by cosine similarity and filters by minimum score", async () => {
    const store = await open()
    await store.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await store.replaceFile("b.ts", "h2", [chunk("b.ts", 1, [0, 1, 0])])

    const hits = await store.search([1, 0, 0], { limit: 5, minScore: 0.5 })

    expect(hits.map((hit) => hit.path)).toEqual(["a.ts"])
    expect(hits[0]?.score).toBeCloseTo(1, 5)
    await store.close()
  })

  test("keeps data and file hashes across reopen", async () => {
    const first = await open()
    await first.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await first.close()

    const second = await open()

    expect((await second.fileHashes()).get("a.ts")).toBe("h1")
    expect(await second.search([1, 0, 0], { limit: 5, minScore: 0 })).toHaveLength(1)
    await second.close()
  })

  test("clears the index when the model or dimension changes", async () => {
    const first = await open("m1")
    await first.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await first.close()

    const otherModel = await open("m2")

    expect((await otherModel.fileHashes()).size).toBe(0)
    expect(await otherModel.search([1, 0, 0], { limit: 5, minScore: 0 })).toEqual([])
    await otherModel.close()
  })

  test("remembers the hash of a file that has no chunks", async () => {
    const store = await open()
    await store.replaceFile("empty.ts", "h-empty", [])

    expect((await store.fileHashes()).get("empty.ts")).toBe("h-empty")
    expect(await store.search([1, 0, 0], { limit: 5, minScore: 0 })).toEqual([])
    await store.close()
  })

  test("replaces and removes a file's rows, including quotes in paths", async () => {
    const store = await open()
    const path = "it's/a.ts"
    await store.replaceFile(path, "h1", [chunk(path, 1, [1, 0, 0]), chunk(path, 5, [1, 0, 0])])
    await store.replaceFile(path, "h2", [chunk(path, 9, [1, 0, 0])])

    const hits = await store.search([1, 0, 0], { limit: 10, minScore: 0 })
    expect(hits.map((hit) => hit.startLine)).toEqual([9])
    expect((await store.fileHashes()).get(path)).toBe("h2")

    await store.removeFile(path)
    expect((await store.fileHashes()).has(path)).toBe(false)
    expect(await store.search([1, 0, 0], { limit: 10, minScore: 0 })).toEqual([])
    await store.close()
  })

  test("clear removes every row and hash", async () => {
    const store = await open()
    await store.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await store.clear()

    expect((await store.fileHashes()).size).toBe(0)
    await store.close()
  })
})

interface FakeCollection {
  size: number
  points: Array<{ id: string; vector: number[]; payload: Record<string, unknown> }>
}

/** In-memory stand-in for the Qdrant REST endpoints the store uses. */
function fakeQdrant() {
  const collections = new Map<string, FakeCollection>()
  const calls: Array<{ method: string; path: string }> = []

  const fetchFake = async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
    const url = new URL(String(input))
    const method = init?.method ?? "GET"
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ method, path: url.pathname })
    const match = /^\/collections\/([^/]+)(\/.*)?$/.exec(url.pathname)
    if (!match) {
      return json({ status: "not found" }, 404)
    }
    return handle(collections, match[1] ?? "", match[2] ?? "", method, body)
  }
  return { fetch: fetchFake as typeof fetch, collections, calls }
}

function handle(
  collections: Map<string, FakeCollection>,
  name: string,
  rest: string,
  method: string,
  body: any,
): Response {
  if (rest === "" && method === "GET") {
    const collection = collections.get(name)
    return collection
      ? json({ result: { config: { params: { vectors: { size: collection.size } } } } })
      : json({ status: "not found" }, 404)
  }
  if (rest === "" && method === "PUT") {
    collections.set(name, { size: body.vectors.size, points: [] })
    return json({ result: true })
  }
  if (rest === "" && method === "DELETE") {
    collections.delete(name)
    return json({ result: true })
  }
  const collection = collections.get(name)
  if (!collection) {
    return json({ status: "not found" }, 404)
  }
  if (rest === "/points" && method === "PUT") {
    for (const point of body.points) {
      collection.points = collection.points.filter((existing) => existing.id !== point.id)
      collection.points.push(point)
    }
    return json({ result: { status: "completed" } })
  }
  if (rest.startsWith("/points/delete") && method === "POST") {
    const path = body.filter.must[0].match.value
    collection.points = collection.points.filter((point) => point.payload.path !== path)
    return json({ result: { status: "completed" } })
  }
  if (rest === "/points/scroll") {
    return json({ result: { points: collection.points, next_page_offset: null } })
  }
  if (rest === "/points/search") {
    return json({ result: searchPoints(collection, body) })
  }
  return json({ status: "unsupported" }, 400)
}

function searchPoints(collection: FakeCollection, body: any) {
  return collection.points
    .filter((point) => point.payload.marker !== true)
    .map((point) => ({ score: cosine(point.vector, body.vector), payload: point.payload }))
    .filter((hit) => hit.score >= body.score_threshold)
    .sort((a, b) => b.score - a.score)
    .slice(0, body.limit)
}

function cosine(a: number[], b: number[]): number {
  const dot = a.reduce((sum, value, index) => sum + value * (b[index] ?? 0), 0)
  const norm = (vector: number[]) => Math.hypot(...vector)
  return dot / (norm(a) * norm(b))
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
}

describe("Qdrant store", () => {
  const url = "http://qdrant.test:6333"

  const open = (fake: ReturnType<typeof fakeQdrant>, dimension = DIM): Promise<VectorStore> =>
    openQdrantStore({ url, apiKey: "key", collection: "code", dimension, fetch: fake.fetch })

  test("creates the collection and searches with a score threshold", async () => {
    const fake = fakeQdrant()
    const store = await open(fake)
    await store.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await store.replaceFile("b.ts", "h2", [chunk("b.ts", 1, [0, 1, 0])])

    const hits = await store.search([1, 0, 0], { limit: 5, minScore: 0.5 })

    expect(fake.collections.get("code")?.size).toBe(DIM)
    expect(hits.map((hit) => hit.path)).toEqual(["a.ts"])
    expect(hits[0]?.score).toBeCloseTo(1, 5)
  })

  test("recreates the collection when the dimension differs", async () => {
    const fake = fakeQdrant()
    const first = await open(fake, DIM)
    await first.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])

    const second = await open(fake, 2)

    expect(fake.collections.get("code")?.size).toBe(2)
    expect((await second.fileHashes()).size).toBe(0)
  })

  test("reads file hashes back and removes a file by path", async () => {
    const fake = fakeQdrant()
    const store = await open(fake)
    await store.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0]), chunk("a.ts", 3, [1, 0, 0])])
    await store.replaceFile("b.ts", "h2", [chunk("b.ts", 1, [0, 1, 0])])
    await store.removeFile("a.ts")

    const hashes = await store.fileHashes()
    expect([...hashes.entries()]).toEqual([["b.ts", "h2"]])
  })

  test("a file with no chunks keeps its hash but never appears in search", async () => {
    const fake = fakeQdrant()
    const store = await open(fake)
    await store.replaceFile("empty.ts", "h-empty", [])

    expect((await store.fileHashes()).get("empty.ts")).toBe("h-empty")
    expect(await store.search([1, 0, 0], { limit: 5, minScore: -1 })).toEqual([])
  })

  test("clear empties the collection", async () => {
    const fake = fakeQdrant()
    const store = await open(fake)
    await store.replaceFile("a.ts", "h1", [chunk("a.ts", 1, [1, 0, 0])])
    await store.clear()

    expect((await store.fileHashes()).size).toBe(0)
  })

  test("reports a clear error when the server cannot be reached", async () => {
    const unreachable = (async (_input: string | URL | Request): Promise<Response> => {
      throw new TypeError("fetch failed")
    }) as typeof fetch

    const error = await openQdrantStore({ url, collection: "code", dimension: DIM, fetch: unreachable }).catch(
      (caught: unknown) => caught,
    )

    expect(error).toBeInstanceOf(Error)
    expect((error as Error).message).toBe(`Failed to connect to Qdrant at ${url}`)
    expect((error as Error).cause).toBeInstanceOf(TypeError)
  })
})

test("LanceDB accepts many files written at the same time", async () => {
  const directory = await mkdtemp(join(tmpdir(), "code-search-parallel-"))
  try {
    const store = await openLanceStore({ directory, dimension: 2, model: "m" })
    const paths = Array.from({ length: 10 }, (_, index) => `f${index}.ts`)
    await Promise.all(
      paths.map((path) =>
        store.replaceFile(path, "h", [{ path, startLine: 1, endLine: 1, text: path, vector: [1, 0] }]),
      ),
    )
    expect((await store.fileHashes()).size).toBe(10)
    expect(await store.search([1, 0], { limit: 20, minScore: 0 })).toHaveLength(10)
    await store.close()
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
})

describe("LanceDB store shared by two processes", () => {
  test("still lists a file whose manifest entry the other one overwrote", async () => {
    const directory = await mkdtemp(join(process.env.TMPDIR ?? tmpdir(), "store-two-"))
    const options = { directory, dimension: DIM, model: "m1" }
    const first = await openLanceStore(options)
    const second = await openLanceStore(options)
    await first.replaceFile("private.ts", "h1", [chunk("private.ts", 1, [1, 0, 0])])
    await second.replaceFile("b.ts", "h2", [chunk("b.ts", 1, [0, 1, 0])])

    expect([...(await second.fileHashes()).keys()].sort()).toEqual(["b.ts", "private.ts"])
    await second.removeFile("private.ts")
    expect((await second.search([1, 0, 0], { limit: 5, minScore: 0 })).map((hit) => hit.path)).toEqual(["b.ts"])
    await first.close()
    await second.close()
    await rm(directory, { recursive: true, force: true })
  })
})
