export type FetchFn = typeof fetch

export interface JsonRequest {
  label: string
  url: string
  headers: Record<string, string>
  body: unknown
  timeoutMs: number
  fetch: FetchFn
}

/** Errors never include the URL body or headers, so the API key cannot leak into logs. */
export async function postJson(request: JsonRequest): Promise<unknown> {
  const response = await request.fetch(request.url, {
    method: "POST",
    headers: { "content-type": "application/json", ...request.headers },
    body: JSON.stringify(request.body),
    signal: AbortSignal.timeout(request.timeoutMs),
  })
  if (!response.ok) {
    throw new Error(`${request.label} embedding request failed with HTTP ${response.status}`)
  }
  try {
    return await response.json()
  } catch (error) {
    throw new Error(`${request.label} returned a body that is not JSON`, { cause: error })
  }
}

export function bearerHeaders(apiKey: string | undefined): Record<string, string> {
  return apiKey ? { authorization: `Bearer ${apiKey}` } : {}
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null
}

/** Checks the count and shape of returned vectors; a short or ragged reply would corrupt the index. */
export function checkVectors(label: string, vectors: unknown, expected: number): number[][] {
  if (!Array.isArray(vectors)) throw new Error(`${label} response has no vector list`)
  if (vectors.length !== expected) {
    throw new Error(`${label} returned ${vectors.length} vectors for ${expected} texts`)
  }
  const dimension = isVector(vectors[0]) ? vectors[0].length : 0
  for (const vector of vectors) {
    if (!isVector(vector) || vector.length !== dimension) {
      throw new Error(`${label} returned vectors with a malformed or mixed shape`)
    }
  }
  return vectors
}

/** OpenAI-style replies carry `data[].embedding`, optionally with an `index` that sets the order. */
export function openAiVectors(label: string, body: unknown, expected: number): number[][] {
  const data = isRecord(body) ? body.data : undefined
  if (!Array.isArray(data)) throw new Error(`${label} response has no data array`)
  const vectors = data
    .map((item) => (isRecord(item) ? item : {}))
    .sort((a, b) => orderOf(a) - orderOf(b))
    .map((item) => item.embedding)
  return checkVectors(label, vectors, expected)
}

function orderOf(item: Record<string, unknown>): number {
  return typeof item.index === "number" ? item.index : 0
}

function isVector(value: unknown): value is number[] {
  return Array.isArray(value) && value.length > 0 && value.every((x) => typeof x === "number" && Number.isFinite(x))
}
