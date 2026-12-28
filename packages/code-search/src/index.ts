import { createHash } from "node:crypto"
import { basename, join } from "node:path"
import { createEmbedder } from "./embed"
import { CodeSearch, type CodeSearchOptions } from "./engine"
import { openLanceStore } from "./store/lancedb"
import { openQdrantStore } from "./store/qdrant"
import type { Embedder, EmbedderConfig, VectorStore } from "./types"

export { CodeSearch } from "./engine"
export { useWatcherBinding } from "./watch"
export type { CodeSearchOptions, CodeSearchState, CodeSearchStatus, CodeSearchListener } from "./engine"
export type * from "./types"

const DEFAULT_QDRANT_URL = "http://localhost:6333"

/** Dimensions of known models, from the provider model table. Unknown models are probed instead. */
const KNOWN_DIMENSIONS: Partial<Record<EmbedderConfig["provider"], Record<string, number>>> = {
  openai: { "text-embedding-3-small": 1536, "text-embedding-3-large": 3072, "text-embedding-ada-002": 1536 },
  ollama: { "nomic-embed-text": 768, "mxbai-embed-large": 1024, "all-minilm": 384 },
  gemini: { "gemini-embedding-001": 3072, "text-embedding-004": 768, "embedding-001": 768 },
  mistral: { "codestral-embed-2505": 1536, "codestral-embed": 1536, "mistral-embed": 1024 },
  voyage: { "voyage-code-3": 1024, "voyage-3": 1024, "voyage-3-lite": 512 },
  bedrock: { "amazon.titan-embed-text-v2:0": 1024, "amazon.titan-embed-text-v1": 1536, "cohere.embed-english-v3": 1024 },
  openrouter: {
    "openai/text-embedding-3-small": 1536,
    "openai/text-embedding-3-large": 3072,
    "google/gemini-embedding-2-preview": 3072,
  },
  "vercel-ai-gateway": { "text-embedding-3-small": 1536 },
}

export interface YukiOshiSearchConfig extends EmbedderConfig, Omit<CodeSearchOptions, "provider"> {
  root: string
  /** Data folder of the program; the LanceDB store lives in its "v2" subfolder unless lancedb.directory is set. */
  storageDir: string
  /** Overrides the model's known dimension; a probe that disagrees with it is an error. */
  dimension?: number
  vectorStore?: "lancedb" | "qdrant"
  lancedb?: { directory?: string }
  qdrant?: { url?: string; apiKey?: string }
}

export type YukiOshiSearchOptions = Omit<YukiOshiSearchConfig, "root" | "storageDir">

/** Builds the embedder and store from config. The returned engine owns both and closes the store on dispose. */
export async function yukiOshiSearch(config: YukiOshiSearchConfig): Promise<CodeSearch> {
  const embedder = createEmbedder(embedderConfig(config))
  const dimension = await resolveDimension(embedder, config)
  const store = await openStore(config, embedder.model, dimension)
  return new CodeSearch(config.root, embedder, store, config)
}

function embedderConfig(config: YukiOshiSearchConfig): EmbedderConfig {
  return {
    provider: config.provider,
    model: config.model,
    apiKey: config.apiKey,
    baseUrl: config.baseUrl,
    region: config.region,
    profile: config.profile,
    specificProvider: config.specificProvider,
  }
}

async function resolveDimension(embedder: Embedder, config: YukiOshiSearchConfig): Promise<number> {
  const known = config.dimension ?? KNOWN_DIMENSIONS[config.provider]?.[embedder.model]
  if (known !== undefined && config.dimension === undefined) return known

  const probed = await probeDimension(embedder)
  if (known !== undefined && probed !== known) {
    throw new Error(`Model ${embedder.model} returned ${probed}-dimension vectors, but ${known} is expected`)
  }
  return probed
}

async function probeDimension(embedder: Embedder): Promise<number> {
  const [vector] = await embedder.embed(["test"], "document")
  if (vector === undefined || vector.length === 0) {
    throw new Error(`Model ${embedder.model} returned no vector while probing its dimension`)
  }
  return vector.length
}

function openStore(config: YukiOshiSearchConfig, model: string, dimension: number): Promise<VectorStore> {
  if (config.vectorStore === "qdrant") {
    return openQdrantStore({
      url: config.qdrant?.url ?? DEFAULT_QDRANT_URL,
      apiKey: config.qdrant?.apiKey,
      // Qdrant only checks the vector size, so the model is part of the name to keep models apart.
      collection: `yukioshi_code_${sha256(`${config.root}\n${model}`)}`,
      dimension,
    })
  }
  return openLanceStore({
    directory: lanceDirectory(config),
    dimension,
    model,
  })
}

/**
 * The "v2" folder keeps the store apart from the layout of older versions. A folder the user chose is shared by
 * all their projects, so each workspace gets its own store there; sharing one would delete the others' files.
 */
export function lanceDirectory(config: Pick<YukiOshiSearchConfig, "root" | "storageDir" | "lancedb">): string {
  const chosen = config.lancedb?.directory
  if (chosen === undefined) return join(config.storageDir, "v2")
  return join(chosen, "v2", `${basename(config.root)}-${sha256(config.root).slice(0, 16)}`)
}

function sha256(text: string): string {
  return createHash("sha256").update(text).digest("hex")
}
