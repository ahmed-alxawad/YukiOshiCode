import { describe, expect, test } from "bun:test"
import type { InvokeModelCommand } from "@aws-sdk/client-bedrock-runtime"
import { createEmbedder, resolveCompatibleUrl, withRetries } from "../src/embed"
import type { EmbedderConfig } from "../src/types"

interface RecordedCall {
  url: string
  init: RequestInit
}

/** Fake fetch that replies with the given JSON body and status; never touches the network. */
function fakeFetch(body: unknown, status = 200) {
  const calls: RecordedCall[] = []
  const fetchFn = async (input: string | URL | Request, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
  }
  return { fetch: fetchFn as unknown as typeof fetch, calls }
}

function sentBody(call: RecordedCall): Record<string, unknown> {
  return JSON.parse(String(call.init.body))
}

describe("createEmbedder validation", () => {
  test("missing api key throws at creation", () => {
    expect(() => createEmbedder({ provider: "openai" })).toThrow("indexing.openai.apiKey")
  })

  test("openai-compatible needs a base URL and a model", () => {
    expect(() => createEmbedder({ provider: "openai-compatible", model: "m" })).toThrow("baseUrl")
    expect(() => createEmbedder({ provider: "openai-compatible", baseUrl: "https://e.test/v1" })).toThrow("indexing.model")
  })

  test("default models come from the spec table", () => {
    expect(createEmbedder({ provider: "openai", apiKey: "k" }).model).toBe("text-embedding-3-small")
    expect(createEmbedder({ provider: "ollama" }).model).toBe("nomic-embed-text")
    expect(createEmbedder({ provider: "voyage", apiKey: "k" }).model).toBe("voyage-code-3")
    expect(createEmbedder({ provider: "mistral", apiKey: "k" }).model).toBe("codestral-embed-2505")
  })

  test("unsupported Bedrock model family throws at creation", () => {
    expect(() => createEmbedder({ provider: "bedrock", model: "anthropic.claude-x" })).toThrow("Unsupported Bedrock")
  })
})

describe("OpenAI-style providers", () => {
  test("openai sends bearer auth and returns vectors in index order", async () => {
    const fake = fakeFetch({
      data: [
        { index: 1, embedding: [0, 1] },
        { index: 0, embedding: [1, 0] },
      ],
    })
    const embedder = createEmbedder({ provider: "openai", apiKey: "sk-test" }, { fetch: fake.fetch })
    const vectors = await embedder.embed(["a", "b"], "document")
    expect(vectors).toEqual([
      [1, 0],
      [0, 1],
    ])
    expect(fake.calls[0].url).toBe("https://api.openai.com/v1/embeddings")
    expect(sentBody(fake.calls[0])).toEqual({ model: "text-embedding-3-small", input: ["a", "b"] })
    expect((fake.calls[0].init.headers as Record<string, string>).authorization).toBe("Bearer sk-test")
  })

  test("openai-compatible appends /embeddings to a base URL", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1, 2] }] })
    const embedder = createEmbedder(
      { provider: "openai-compatible", baseUrl: "https://llm.test/v1/", model: "m" },
      { fetch: fake.fetch },
    )
    await embedder.embed(["x"], "query")
    expect(fake.calls[0].url).toBe("https://llm.test/v1/embeddings")
  })

  test("openai-compatible keeps a full Azure deployment URL with its query", () => {
    const url = "https://r.openai.azure.com/openai/deployments/d/embeddings?api-version=2024-02-01"
    expect(resolveCompatibleUrl(url)).toBe(url)
  })

  test("openai-compatible keeps a Databricks invocations URL", () => {
    const url = "https://host.databricks.test/serving-endpoints/emb/invocations"
    expect(resolveCompatibleUrl(url)).toBe(url)
  })

  test("openai-compatible without an api key sends no authorization header", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    await createEmbedder({ provider: "openai-compatible", baseUrl: "https://e.test", model: "m" }, { fetch: fake.fetch })
      .embed(["x"], "document")
    expect((fake.calls[0].init.headers as Record<string, string>).authorization).toBeUndefined()
  })

  test("voyage sends input_type document for indexing and query for search", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    const embedder = createEmbedder({ provider: "voyage", apiKey: "k" }, { fetch: fake.fetch })
    await embedder.embed(["x"], "document")
    await embedder.embed(["y"], "query")
    expect(sentBody(fake.calls[0]).input_type).toBe("document")
    expect(sentBody(fake.calls[1]).input_type).toBe("query")
  })

  test("openrouter pins the upstream provider when specificProvider is set", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    const config: EmbedderConfig = { provider: "openrouter", apiKey: "k", specificProvider: "Azure" }
    await createEmbedder(config, { fetch: fake.fetch }).embed(["x"], "document")
    expect(sentBody(fake.calls[0]).provider).toEqual({ order: ["Azure"], allow_fallbacks: false })
  })

  test("openrouter without specificProvider sends no provider field", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    await createEmbedder({ provider: "openrouter", apiKey: "k" }, { fetch: fake.fetch }).embed(["x"], "document")
    expect(sentBody(fake.calls[0])).not.toHaveProperty("provider")
  })
})

describe("ollama", () => {
  test("defaults to the local address and the /api/embed route", async () => {
    const fake = fakeFetch({ embeddings: [[0.5, 0.25]] })
    const vectors = await createEmbedder({ provider: "ollama" }, { fetch: fake.fetch }).embed(["x"], "document")
    expect(vectors).toEqual([[0.5, 0.25]])
    expect(fake.calls[0].url).toBe("http://localhost:11434/api/embed")
    expect(sentBody(fake.calls[0])).toEqual({ model: "nomic-embed-text", input: ["x"] })
  })
})

describe("gemini and other fixed-endpoint providers", () => {
  test("gemini uses the OpenAI-compatible endpoint", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    await createEmbedder({ provider: "gemini", apiKey: "k" }, { fetch: fake.fetch }).embed(["x"], "document")
    expect(fake.calls[0].url).toBe("https://generativelanguage.googleapis.com/v1beta/openai/embeddings")
  })
})

describe("failure handling", () => {
  test("non-2xx throws without the API key in the message", async () => {
    const fake = fakeFetch({ error: "bad key sk-secret" }, 401)
    const embedder = createEmbedder({ provider: "mistral", apiKey: "sk-secret" }, { fetch: fake.fetch })
    const error = await embedder.embed(["x"], "document").catch((e: unknown) => e)
    expect(error).toBeInstanceOf(Error)
    expect((error as Error).message).toContain("HTTP 401")
    expect((error as Error).message).not.toContain("sk-secret")
  })

  test("wrong vector count throws", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1] }] })
    const embedder = createEmbedder({ provider: "openai", apiKey: "k" }, { fetch: fake.fetch })
    await expect(embedder.embed(["a", "b"], "document")).rejects.toThrow("1 vectors for 2 texts")
  })

  test("mixed vector dimensions throw", async () => {
    const fake = fakeFetch({ data: [{ embedding: [1, 2] }, { embedding: [1] }] })
    const embedder = createEmbedder({ provider: "openai", apiKey: "k" }, { fetch: fake.fetch })
    await expect(embedder.embed(["a", "b"], "document")).rejects.toThrow("malformed or mixed shape")
  })

  test("non-numeric values throw", async () => {
    const fake = fakeFetch({ data: [{ embedding: ["x"] }] })
    const embedder = createEmbedder({ provider: "openai", apiKey: "k" }, { fetch: fake.fetch })
    await expect(embedder.embed(["a"], "document")).rejects.toThrow("malformed")
  })

  test("empty input returns no vectors without a request", async () => {
    const fake = fakeFetch({ data: [] })
    const vectors = await createEmbedder({ provider: "openai", apiKey: "k" }, { fetch: fake.fetch }).embed([], "document")
    expect(vectors).toEqual([])
    expect(fake.calls.length).toBe(0)
  })
})

describe("bedrock", () => {
  function fakeBedrock(reply: (command: InvokeModelCommand) => unknown) {
    const commands: InvokeModelCommand[] = []
    const client = {
      async send(command: InvokeModelCommand) {
        commands.push(command)
        return { body: new TextEncoder().encode(JSON.stringify(reply(command))) }
      },
    }
    return { client, commands }
  }

  test("Titan makes one request per text and reads embedding", async () => {
    const fake = fakeBedrock((command) => {
      const input = JSON.parse(String(command.input.body)) as { inputText: string }
      return { embedding: [input.inputText.length, 1] }
    })
    const embedder = createEmbedder({ provider: "bedrock" }, { bedrockClient: fake.client })
    const vectors = await embedder.embed(["ab", "cde"], "document")
    expect(vectors).toEqual([
      [2, 1],
      [3, 1],
    ])
    expect(fake.commands.length).toBe(2)
    expect(fake.commands[0].input.modelId).toBe("amazon.titan-embed-text-v2:0")
  })

  test("Cohere sends all texts once with input_type from purpose", async () => {
    const fake = fakeBedrock(() => ({ embeddings: [[1, 0], [0, 1]] }))
    const embedder = createEmbedder(
      { provider: "bedrock", model: "cohere.embed-english-v3" },
      { bedrockClient: fake.client },
    )
    const vectors = await embedder.embed(["a", "b"], "query")
    expect(vectors).toEqual([
      [1, 0],
      [0, 1],
    ])
    expect(fake.commands.length).toBe(1)
    expect(JSON.parse(String(fake.commands[0].input.body))).toEqual({
      texts: ["a", "b"],
      input_type: "search_query",
    })
  })

  test("Titan reply without an embedding throws", async () => {
    const fake = fakeBedrock(() => ({}))
    const embedder = createEmbedder({ provider: "bedrock" }, { bedrockClient: fake.client })
    await expect(embedder.embed(["a"], "document")).rejects.toThrow("malformed")
  })
})

describe("withRetries", () => {
  test("retries until success", async () => {
    let calls = 0
    const result = await withRetries(
      async () => {
        calls++
        if (calls < 3) throw new Error(`fail ${calls}`)
        return "ok"
      },
      3,
      1,
    )
    expect(result).toBe("ok")
    expect(calls).toBe(3)
  })

  test("rethrows the last error after the final retry", async () => {
    let calls = 0
    const error = await withRetries(
      async () => {
        calls++
        throw new Error(`fail ${calls}`)
      },
      2,
      1,
    ).catch((e: unknown) => e)
    expect((error as Error).message).toBe("fail 3")
    expect(calls).toBe(3)
  })
})
