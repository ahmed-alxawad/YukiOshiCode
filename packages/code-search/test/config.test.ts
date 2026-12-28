import { expect, test } from "bun:test"
import { IndexingConfig, openOptions } from "../src/config"

test("accepts an empty section and rejects unknown keys", () => {
  expect(IndexingConfig.safeParse({}).success).toBe(true)
  expect(IndexingConfig.safeParse({ enabled: true, unknownKey: 1 }).success).toBe(false)
  expect(IndexingConfig.safeParse({ openai: { apiKey: "k", extra: "x" } }).success).toBe(false)
})

test("keeps the documented numeric ranges", () => {
  expect(IndexingConfig.safeParse({ searchMinScore: 1.5 }).success).toBe(false)
  expect(IndexingConfig.safeParse({ searchMinScore: 0 }).success).toBe(true)
  expect(IndexingConfig.safeParse({ searchMaxResults: 0 }).success).toBe(false)
  expect(IndexingConfig.safeParse({ embeddingBatchSize: 2.5 }).success).toBe(false)
  expect(IndexingConfig.safeParse({ dimension: null }).success).toBe(true)
})

test("normalises file extensions to lowercase, dotted, sorted and unique", () => {
  const parsed = IndexingConfig.parse({ fileExtensions: ["TS", ".py", "ts", " .Go "] })
  expect(parsed.fileExtensions).toEqual([".go", ".py", ".ts"])
  expect(IndexingConfig.safeParse({ fileExtensions: [] }).success).toBe(false)
  expect(IndexingConfig.safeParse({ fileExtensions: ["."] }).success).toBe(false)
})

test("needs an OpenAI key by default and never echoes it", () => {
  const missing = openOptions(IndexingConfig.parse({}))
  expect(missing.configured).toBe(false)

  const set = openOptions(IndexingConfig.parse({ openai: { apiKey: "sk-secret-value" } }))
  expect(set.configured).toBe(true)
  if (set.configured) {
    expect(set.options.provider).toBe("openai")
    expect(set.options.apiKey).toBe("sk-secret-value")
  }
})

test("reads only the chosen provider's section", () => {
  const result = openOptions(
    IndexingConfig.parse({ provider: "gemini", openai: { apiKey: "sk-openai-secret" } }),
  )
  expect(result.configured).toBe(false)
  if (!result.configured) expect(result.reason).not.toContain("sk-openai-secret")
})

test("maps the section fields and the search options", () => {
  const result = openOptions(
    IndexingConfig.parse({
      provider: "bedrock",
      model: null,
      vectorStore: "qdrant",
      searchMinScore: 0.5,
      searchMaxResults: 20,
      embeddingBatchSize: 30,
      scannerMaxBatchRetries: 5,
      fileExtensions: ["py"],
      bedrock: { region: "eu-west-1", profile: "work" },
      qdrant: { url: "http://qdrant.internal:6333" },
    }),
  )
  expect(result.configured).toBe(true)
  if (!result.configured) return
  expect(result.options).toMatchObject({
    provider: "bedrock",
    model: undefined,
    region: "eu-west-1",
    profile: "work",
    vectorStore: "qdrant",
    minScore: 0.5,
    maxResults: 20,
    batchSize: 30,
    retries: 5,
    extensions: [".py"],
    qdrant: { url: "http://qdrant.internal:6333" },
  })
  expect(result.options.dimension).toBeUndefined()
})

test("ollama works without a key and openai-compatible needs a base URL and a model", () => {
  expect(openOptions(IndexingConfig.parse({ provider: "ollama" })).configured).toBe(true)

  const noUrl = openOptions(IndexingConfig.parse({ provider: "openai-compatible", model: "m" }))
  expect(noUrl.configured).toBe(false)

  const noModel = openOptions(
    IndexingConfig.parse({ provider: "openai-compatible", "openai-compatible": { baseUrl: "https://x/v1" } }),
  )
  expect(noModel.configured).toBe(false)

  const ready = openOptions(
    IndexingConfig.parse({
      provider: "openai-compatible",
      model: "embed-1",
      "openai-compatible": { baseUrl: "https://x/v1/embeddings" },
    }),
  )
  expect(ready.configured).toBe(true)
  if (ready.configured) expect(ready.options.baseUrl).toBe("https://x/v1/embeddings")
})
