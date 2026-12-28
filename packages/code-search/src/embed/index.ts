import type { Embedder, EmbedderConfig, EmbedPurpose, ProviderName } from "../types"
import { type BedrockClient, createBedrockEmbedder } from "./bedrock"
import { bearerHeaders, checkVectors, type FetchFn, isRecord, openAiVectors, postJson } from "./http"

export interface EmbedderDeps {
  fetch?: FetchFn
  bedrockClient?: BedrockClient
}

export { withRetries } from "./retry"

const DEFAULT_TIMEOUT_MS = 60_000
/** Local models can be slow to load on first use. */
const OLLAMA_TIMEOUT_MS = 120_000

const DEFAULT_MODELS: Partial<Record<ProviderName, string>> = {
  openai: "text-embedding-3-small",
  ollama: "nomic-embed-text",
  gemini: "gemini-embedding-001",
  mistral: "codestral-embed-2505",
  voyage: "voyage-code-3",
  bedrock: "amazon.titan-embed-text-v2:0",
  openrouter: "openai/text-embedding-3-small",
  "vercel-ai-gateway": "text-embedding-3-small",
}

const FIXED_ENDPOINTS: Partial<Record<ProviderName, string>> = {
  openai: "https://api.openai.com/v1/embeddings",
  gemini: "https://generativelanguage.googleapis.com/v1beta/openai/embeddings",
  mistral: "https://api.mistral.ai/v1/embeddings",
  "vercel-ai-gateway": "https://ai-gateway.vercel.sh/v1/embeddings",
  openrouter: "https://openrouter.ai/api/v1/embeddings",
  voyage: "https://api.voyageai.com/v1/embeddings",
}

const KEY_REQUIRED: ReadonlySet<ProviderName> = new Set([
  "openai",
  "gemini",
  "mistral",
  "vercel-ai-gateway",
  "openrouter",
  "voyage",
])

const OLLAMA_DEFAULT_URL = "http://localhost:11434"

/** Everything a provider needs to turn texts into one HTTP call and read the vectors back. */
interface HttpEmbedderSpec {
  model: string
  label: string
  url: string
  headers: Record<string, string>
  timeoutMs: number
  buildBody(texts: string[], purpose: EmbedPurpose): unknown
  readVectors(body: unknown, expected: number): number[][]
}

export function createEmbedder(config: EmbedderConfig, deps: EmbedderDeps = {}): Embedder {
  const fetchFn = deps.fetch ?? fetch
  const model = resolveModel(config)
  switch (config.provider) {
    case "bedrock":
      return createBedrockEmbedder({
        model,
        region: config.region,
        profile: config.profile,
        client: deps.bedrockClient,
      })
    case "ollama":
      return httpEmbedder(ollamaSpec(config, model), fetchFn)
    case "openai-compatible":
      return httpEmbedder(openAiCompatibleSpec(config, model), fetchFn)
    case "voyage":
      return httpEmbedder(voyageSpec(config, model), fetchFn)
    case "openrouter":
      return httpEmbedder(openRouterSpec(config, model), fetchFn)
    default:
      return httpEmbedder(openAiStyleSpec(config.provider, config, model), fetchFn)
  }
}

function resolveModel(config: EmbedderConfig): string {
  const model = config.model || DEFAULT_MODELS[config.provider]
  if (!model) throw new Error(`Missing required setting: indexing.model (no default for ${config.provider})`)
  return model
}

function requireSetting(value: string | undefined, key: string): string {
  if (!value) throw new Error(`Missing required setting: indexing.${key}`)
  return value
}

function requireApiKey(config: EmbedderConfig): string {
  return requireSetting(config.apiKey, `${config.provider}.apiKey`)
}

function httpEmbedder(spec: HttpEmbedderSpec, fetchFn: FetchFn): Embedder {
  return {
    model: spec.model,
    async embed(texts: string[], purpose: EmbedPurpose): Promise<number[][]> {
      if (texts.length === 0) return []
      const body = await postJson({
        label: spec.label,
        url: spec.url,
        headers: spec.headers,
        body: spec.buildBody(texts, purpose),
        timeoutMs: spec.timeoutMs,
        fetch: fetchFn,
      })
      return spec.readVectors(body, texts.length)
    },
  }
}

function openAiStyleSpec(provider: ProviderName, config: EmbedderConfig, model: string): HttpEmbedderSpec {
  const url = FIXED_ENDPOINTS[provider]
  if (!url) throw new Error(`No endpoint for provider ${provider}`)
  if (KEY_REQUIRED.has(provider)) requireApiKey(config)
  return {
    model,
    label: provider,
    url,
    headers: bearerHeaders(config.apiKey),
    timeoutMs: DEFAULT_TIMEOUT_MS,
    buildBody: (texts) => ({ model, input: texts }),
    readVectors: (body, expected) => openAiVectors(provider, body, expected),
  }
}

function openAiCompatibleSpec(config: EmbedderConfig, model: string): HttpEmbedderSpec {
  const baseUrl = requireSetting(config.baseUrl, "openai-compatible.baseUrl")
  return {
    model,
    label: "openai-compatible",
    url: resolveCompatibleUrl(baseUrl),
    headers: compatibleHeaders(config.apiKey),
    timeoutMs: DEFAULT_TIMEOUT_MS,
    buildBody: (texts) => ({ model, input: texts }),
    readVectors: (body, expected) => openAiVectors("openai-compatible", body, expected),
  }
}

/** Azure reads `api-key`, other servers read the bearer token, so both are sent. */
function compatibleHeaders(apiKey: string | undefined): Record<string, string> {
  return apiKey ? { ...bearerHeaders(apiKey), "api-key": apiKey } : {}
}

/** Accepts a base URL (appends /embeddings) or a full endpoint such as an Azure deployment or Databricks serving URL. */
export function resolveCompatibleUrl(baseUrl: string): string {
  let url: URL
  try {
    url = new URL(baseUrl)
  } catch (error) {
    throw new Error("indexing.openai-compatible.baseUrl is not a valid URL", { cause: error })
  }
  const path = url.pathname.replace(/\/+$/, "")
  if (/\/(embeddings|embed|invocations)$/.test(path)) return url.toString()
  url.pathname = `${path}/embeddings`
  return url.toString()
}

function voyageSpec(config: EmbedderConfig, model: string): HttpEmbedderSpec {
  const base = openAiStyleSpec("voyage", config, model)
  return {
    ...base,
    buildBody: (texts, purpose) => ({
      model,
      input: texts,
      input_type: purpose === "query" ? "query" : "document",
    }),
  }
}

/** specificProvider pins the upstream host, and fallbacks are off so the pin is not silently bypassed. */
function openRouterSpec(config: EmbedderConfig, model: string): HttpEmbedderSpec {
  const base = openAiStyleSpec("openrouter", config, model)
  const pin = config.specificProvider
  return {
    ...base,
    buildBody: (texts) => ({
      model,
      input: texts,
      ...(pin ? { provider: { order: [pin], allow_fallbacks: false } } : {}),
    }),
  }
}

function ollamaSpec(config: EmbedderConfig, model: string): HttpEmbedderSpec {
  const base = (config.baseUrl ?? OLLAMA_DEFAULT_URL).replace(/\/+$/, "")
  return {
    model,
    label: "ollama",
    url: `${base}/api/embed`,
    headers: {},
    timeoutMs: OLLAMA_TIMEOUT_MS,
    buildBody: (texts) => ({ model, input: texts }),
    readVectors: (body, expected) =>
      checkVectors("ollama", isRecord(body) ? body.embeddings : undefined, expected),
  }
}
