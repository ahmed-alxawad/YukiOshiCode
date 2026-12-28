import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { CodeSearch, planBatches, type CodeSearchStatus } from "../src/engine"
import { defaultMinScore, limitsFor, truncateForEmbedding } from "../src/limits"
import type { Embedder, EmbedPurpose, SearchHit, StoredChunk, VectorStore } from "../src/types"

class FakeEmbedder implements Embedder {
  readonly model = "fake-model"
  calls: { texts: string[]; purpose: EmbedPurpose }[] = []
  failure: Error | undefined

  async embed(texts: string[], purpose: EmbedPurpose): Promise<number[][]> {
    this.calls.push({ texts, purpose })
    if (this.failure) throw this.failure
    return texts.map((text) => [text.length, 1])
  }
}

class MemoryStore implements VectorStore {
  files = new Map<string, { hash: string; chunks: StoredChunk[] }>()
  lastSearch: { limit: number; minScore: number } | undefined
  closed = false

  async fileHashes(): Promise<Map<string, string>> {
    return new Map([...this.files].map(([path, file]) => [path, file.hash]))
  }

  async replaceFile(path: string, hash: string, chunks: StoredChunk[]): Promise<void> {
    this.files.set(path, { hash, chunks })
  }

  async removeFile(path: string): Promise<void> {
    this.files.delete(path)
  }

  async search(_vector: number[], options: { limit: number; minScore: number }): Promise<SearchHit[]> {
    this.lastSearch = options
    return [...this.files.values()]
      .flatMap((file) => file.chunks)
      .slice(0, options.limit)
      .map((chunk) => ({ ...chunk, score: 1 }))
  }

  async clear(): Promise<void> {
    this.files.clear()
  }

  async close(): Promise<void> {
    this.closed = true
  }
}

let root: string

beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "code-search-test-"))
  await mkdir(join(root, "src"))
  await writeFile(join(root, "src", "a.ts"), "export const alpha = 1\n")
  await writeFile(join(root, "src", "b.ts"), "export const beta = 2\n")
})

afterEach(async () => {
  await rm(root, { recursive: true, force: true })
})

function create(
  embedder: FakeEmbedder,
  store: MemoryStore,
  options: { retries?: number; maxResults?: number; minScore?: number; batchSize?: number; fileConcurrency?: number } = {},
) {
  return new CodeSearch(root, embedder, store, { extensions: [".ts"], watch: false, retryDelayMs: 0, ...options })
}

describe("CodeSearch indexing", () => {
  test("indexes every file and reports the indexed state", async () => {
    const store = new MemoryStore()
    const engine = create(new FakeEmbedder(), store)

    await engine.start()

    expect([...store.files.keys()].sort()).toEqual(["src/a.ts", "src/b.ts"])
    expect(engine.status()).toEqual({ state: "indexed", message: "", processedFiles: 2, totalFiles: 2 })
    await engine.dispose()
  })

  test("skips files whose content hash is already stored", async () => {
    const store = new MemoryStore()
    const first = new FakeEmbedder()
    await create(first, store).start()

    const second = new FakeEmbedder()
    const engine = create(second, store)
    await engine.start()

    expect(second.calls).toEqual([])
    expect(engine.status().processedFiles).toBe(2)
    await engine.dispose()
  })

  test("re-embeds only the file whose content changed", async () => {
    const store = new MemoryStore()
    await create(new FakeEmbedder(), store).start()
    await writeFile(join(root, "src", "b.ts"), "export const beta = 3000\n")

    const embedder = new FakeEmbedder()
    await create(embedder, store).start()

    expect(embedder.calls.flatMap((call) => call.texts).join("\n")).toContain("beta = 3000")
    expect(embedder.calls.flatMap((call) => call.texts).join("\n")).not.toContain("alpha")
  })

  test("removes stored files that no longer exist", async () => {
    const store = new MemoryStore()
    await create(new FakeEmbedder(), store).start()
    await rm(join(root, "src", "a.ts"))

    await create(new FakeEmbedder(), store).start()

    expect([...store.files.keys()]).toEqual(["src/b.ts"])
  })

  test("records an embedder failure as the error state and rethrows it", async () => {
    const embedder = new FakeEmbedder()
    embedder.failure = new Error("provider unreachable")
    const engine = create(embedder, new MemoryStore(), { retries: 0 })

    await expect(engine.start()).rejects.toThrow("provider unreachable")

    expect(engine.status().state).toBe("error")
    expect(engine.status().message).toBe("provider unreachable")
    await engine.dispose()
  })
})

describe("CodeSearch search and status", () => {
  test("embeds the query with the query purpose and caps the limit", async () => {
    const store = new MemoryStore()
    const embedder = new FakeEmbedder()
    const engine = create(embedder, store, { maxResults: 5 })
    await engine.start()

    await engine.search("where is alpha", 500)

    expect(embedder.calls.at(-1)).toEqual({ texts: ["where is alpha"], purpose: "query" })
    expect(store.lastSearch).toEqual({ limit: 5, minScore: 0.4 })
    await engine.dispose()
  })

  test("notifies status listeners until they unsubscribe", async () => {
    const seen: CodeSearchStatus[] = []
    const engine = create(new FakeEmbedder(), new MemoryStore())
    const unsubscribe = engine.onStatus((status) => seen.push(status))

    await engine.start()
    const count = seen.length
    unsubscribe()
    await engine.dispose()

    expect(count).toBeGreaterThan(0)
    expect(seen.at(-1)?.state).toBe("indexed")
  })

  test("dispose closes the store and start is idempotent", async () => {
    const store = new MemoryStore()
    const engine = create(new FakeEmbedder(), store)

    await engine.start()
    await engine.start()
    await engine.dispose()

    expect(store.closed).toBe(true)
    expect(store.files.size).toBe(2)
  })
})

describe("CodeSearch recovery and limits", () => {
  test("a failed start is tried again by the next start call, which resets the error state", async () => {
    const embedder = new FakeEmbedder()
    embedder.failure = new Error("provider unreachable")
    const store = new MemoryStore()
    const engine = create(embedder, store, { retries: 0 })

    await expect(engine.start()).rejects.toThrow("provider unreachable")
    expect(engine.status().state).toBe("error")

    embedder.failure = undefined
    await engine.start()

    expect(engine.status().state).toBe("indexed")
    expect(store.files.size).toBe(2)
    await engine.dispose()
  })

  test("uses a per-model default minimum score when none is given", async () => {
    const store = new MemoryStore()
    const engine = create(new FakeEmbedder(), store)
    await engine.start()
    await engine.search("q", 5)

    expect(store.lastSearch?.minScore).toBe(0.4)
    await engine.dispose()
    expect(defaultMinScore("codestral-embed-2505")).toBe(0.3)
    expect(defaultMinScore("gemini-embedding-001")).toBe(0.35)
  })

  test("indexes several files at once without embedding any file twice", async () => {
    await writeFile(join(root, "src", "c.ts"), "export const gamma = 3\n")
    const store = new MemoryStore()
    const embedder = new FakeEmbedder()
    const engine = create(embedder, store, { fileConcurrency: 2 })

    await engine.start()

    expect(embedder.calls.length).toBe(3)
    expect(engine.status()).toEqual({ state: "indexed", message: "", processedFiles: 3, totalFiles: 3 })
    await engine.dispose()
  })

  test("batches by item count and provider token budget", () => {
    const chunk = (text: string) => ({ path: "a.ts", startLine: 1, endLine: 1, text })
    const big = chunk("x".repeat(3 * 600))
    const budget = { maxTokensPerBatch: 1000, maxTokensPerItem: 8191 }
    const batches = planBatches([chunk("a"), chunk("b"), chunk("c"), big, big], 10, budget)

    expect(batches.map((batch) => batch.length)).toEqual([4, 1])
    expect(planBatches([chunk("a"), chunk("b"), chunk("c")], 2, limitsFor("openai")).map((b) => b.length)).toEqual([2, 1])
  })

  test("truncates over-long text only for embedding, rounding tokens up", () => {
    expect(truncateForEmbedding("abcdefgh", 2)).toBe("abcdef")
    expect(truncateForEmbedding("abc", 1)).toBe("abc")
  })
})

describe("CodeSearch changes", () => {
  test("never sends a file that the rules exclude by the time it is read", async () => {
    const embedder = new FakeEmbedder()
    const store = new MemoryStore()
    const engine = create(embedder, store)
    await engine.start()

    // A new ignore rule and a change to the file it names arrive together: the rescan runs first.
    await writeFile(join(root, ".gitignore"), "src/b.ts\n")
    await writeFile(join(root, "src", "b.ts"), "export const secret = 3\n")
    const internal = engine as unknown as { indexAll(watch: boolean): Promise<void>; applyChanges(paths: string[]): Promise<void> }
    await internal.indexAll(false)
    await internal.applyChanges(["src/b.ts"])

    expect([...store.files.keys()]).toEqual(["src/a.ts"])
    expect(embedder.calls.flatMap((call) => call.texts).join()).not.toContain("secret")
    await engine.dispose()
  })
})
