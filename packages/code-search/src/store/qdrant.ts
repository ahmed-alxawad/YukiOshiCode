import { randomUUID } from "node:crypto"
import type { SearchHit, StoredChunk, VectorStore } from "../types.ts"

export interface QdrantOptions {
  url: string
  apiKey?: string
  collection: string
  dimension: number
  fetch?: typeof fetch
}

type Payload = {
  path: string
  startLine: number
  endLine: number
  text: string
  hash: string
  /** Set only on the placeholder point of a file that has no chunks. */
  marker?: boolean
}

interface QdrantPoint {
  id: string
  vector: number[]
  payload: Payload
}

const SCROLL_PAGE_SIZE = 256
// An unresponsive server must not stall the indexing queue forever.
const REQUEST_TIMEOUT_MS = 30_000

/** Points of files with no chunks carry this unit vector; it is excluded from search. */
function markerVector(dimension: number): number[] {
  return Array.from({ length: dimension }, (_, index) => (index === 0 ? 1 : 0))
}

export async function openQdrantStore(options: QdrantOptions): Promise<VectorStore> {
  const client = new QdrantClient(options)
  await client.ensureCollection()
  return new QdrantStore(client, options.dimension)
}

class QdrantClient {
  private readonly baseUrl: string
  private readonly send: typeof fetch

  constructor(private readonly options: QdrantOptions) {
    this.baseUrl = options.url.replace(/\/+$/, "")
    this.send = options.fetch ?? fetch
  }

  get collectionPath(): string {
    return `/collections/${encodeURIComponent(this.options.collection)}`
  }

  async ensureCollection(): Promise<void> {
    const existing = await this.request("GET", this.collectionPath, undefined, [404])
    if (existing.status === 404) {
      await this.createCollection()
      return
    }
    const size = existing.body?.result?.config?.params?.vectors?.size
    if (size !== this.options.dimension) {
      await this.deleteCollection()
      await this.createCollection()
    }
  }

  async createCollection(): Promise<void> {
    await this.request("PUT", this.collectionPath, {
      vectors: { size: this.options.dimension, distance: "Cosine" },
    })
  }

  async deleteCollection(): Promise<void> {
    await this.request("DELETE", this.collectionPath)
  }

  async upsert(points: QdrantPoint[]): Promise<void> {
    await this.request("PUT", `${this.collectionPath}/points?wait=true`, { points })
  }

  async deleteByPath(path: string): Promise<void> {
    await this.request("POST", `${this.collectionPath}/points/delete?wait=true`, {
      filter: { must: [{ key: "path", match: { value: path } }] },
    })
  }

  async search(vector: number[], options: { limit: number; minScore: number }) {
    const response = await this.request("POST", `${this.collectionPath}/points/search`, {
      vector,
      limit: options.limit,
      score_threshold: options.minScore,
      with_payload: true,
      filter: { must_not: [{ key: "marker", match: { value: true } }] },
    })
    return response.body?.result ?? []
  }

  /** Walks every page of the collection; returns the payload of each point. */
  async scrollPayloads(): Promise<Payload[]> {
    const payloads: Payload[] = []
    let offset: string | null = null
    do {
      const response = await this.request("POST", `${this.collectionPath}/points/scroll`, {
        limit: SCROLL_PAGE_SIZE,
        with_payload: true,
        with_vector: false,
        offset,
      })
      const page = response.body?.result
      for (const point of page?.points ?? []) {
        payloads.push(point.payload)
      }
      offset = page?.next_page_offset ?? null
    } while (offset !== null)
    return payloads
  }

  private async request(
    method: string,
    path: string,
    body?: unknown,
    allowedStatuses: number[] = [],
  ): Promise<{ status: number; body: any }> {
    const response = await this.dispatch(method, path, body)
    if (!response.ok && !allowedStatuses.includes(response.status)) {
      const detail = await response.text()
      throw new Error(`Qdrant ${method} ${path} failed with ${response.status}: ${detail}`)
    }
    const text = await response.text()
    return { status: response.status, body: text ? JSON.parse(text) : undefined }
  }

  private async dispatch(method: string, path: string, body?: unknown): Promise<Response> {
    const headers: Record<string, string> = { "content-type": "application/json" }
    if (this.options.apiKey) {
      headers["api-key"] = this.options.apiKey
    }
    try {
      return await this.send(`${this.baseUrl}${path}`, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      })
    } catch (cause) {
      throw new Error(`Failed to connect to Qdrant at ${this.options.url}`, { cause })
    }
  }
}

class QdrantStore implements VectorStore {
  constructor(
    private readonly client: QdrantClient,
    private readonly dimension: number,
  ) {}

  async fileHashes(): Promise<Map<string, string>> {
    const hashes = new Map<string, string>()
    for (const payload of await this.client.scrollPayloads()) {
      hashes.set(payload.path, payload.hash)
    }
    return hashes
  }

  async replaceFile(path: string, hash: string, chunks: StoredChunk[]): Promise<void> {
    await this.client.deleteByPath(path)
    const points =
      chunks.length > 0
        ? chunks.map((chunk) => toPoint(chunk, hash))
        : [markerPoint(path, hash, this.dimension)]
    await this.client.upsert(points)
  }

  async removeFile(path: string): Promise<void> {
    await this.client.deleteByPath(path)
  }

  async search(
    vector: number[],
    options: { limit: number; minScore: number },
  ): Promise<SearchHit[]> {
    const results = await this.client.search(vector, options)
    return results.map(toHit)
  }

  async clear(): Promise<void> {
    await this.client.deleteCollection()
    await this.client.createCollection()
  }

  async close(): Promise<void> {}
}

function toPoint(chunk: StoredChunk, hash: string): QdrantPoint {
  return {
    id: randomUUID(),
    vector: chunk.vector,
    payload: {
      path: chunk.path,
      startLine: chunk.startLine,
      endLine: chunk.endLine,
      text: chunk.text,
      hash,
    },
  }
}

function markerPoint(path: string, hash: string, dimension: number): QdrantPoint {
  return {
    id: randomUUID(),
    vector: markerVector(dimension),
    payload: { path, startLine: 0, endLine: 0, text: "", hash, marker: true },
  }
}

function toHit(point: { score: number; payload: Payload }): SearchHit {
  return {
    path: point.payload.path,
    startLine: point.payload.startLine,
    endLine: point.payload.endLine,
    text: point.payload.text,
    score: point.score,
  }
}
