// The contract between the parts of the package; each part depends only on this file.

export type ProviderName =
  | "openai"
  | "ollama"
  | "openai-compatible"
  | "gemini"
  | "mistral"
  | "vercel-ai-gateway"
  | "bedrock"
  | "openrouter"
  | "voyage"

export interface EmbedderConfig {
  provider: ProviderName
  model?: string
  apiKey?: string
  baseUrl?: string
  region?: string
  profile?: string
  specificProvider?: string
}

/** Some providers embed stored code and search queries differently. */
export type EmbedPurpose = "document" | "query"

export interface Embedder {
  readonly model: string
  /** Returns one vector per text, in the same order. Throws on any failure. */
  embed(texts: string[], purpose: EmbedPurpose): Promise<number[][]>
}

export interface Chunk {
  /** Relative to the workspace root, with forward slashes. */
  path: string
  /** 1-based, inclusive. */
  startLine: number
  endLine: number
  text: string
}

export interface StoredChunk extends Chunk {
  vector: number[]
}

export interface SearchHit extends Chunk {
  /** Cosine similarity; higher is closer. */
  score: number
}

export interface VectorStore {
  /** Hash of each indexed file, so unchanged files are not embedded again after a restart. */
  fileHashes(): Promise<Map<string, string>>
  /** Replaces everything stored for one file. */
  replaceFile(path: string, hash: string, chunks: StoredChunk[]): Promise<void>
  removeFile(path: string): Promise<void>
  search(vector: number[], options: { limit: number; minScore: number }): Promise<SearchHit[]>
  clear(): Promise<void>
  close(): Promise<void>
}
