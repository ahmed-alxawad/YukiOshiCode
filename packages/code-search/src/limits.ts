// Per-provider and per-model limits for embedding requests. Numbers come from the provider docs.

import type { ProviderName } from "./types"

export interface ProviderLimits {
  /** Total estimated tokens allowed in one embedding request. */
  maxTokensPerBatch: number
  /** Estimated tokens allowed for one text; longer texts are truncated for embedding only. */
  maxTokensPerItem: number
}

const UNLIMITED = Number.POSITIVE_INFINITY

const LIMITS: Partial<Record<ProviderName, ProviderLimits>> = {
  openai: { maxTokensPerBatch: 100_000, maxTokensPerItem: 8191 },
  gemini: { maxTokensPerBatch: UNLIMITED, maxTokensPerItem: 2048 },
}

const NO_LIMITS: ProviderLimits = { maxTokensPerBatch: UNLIMITED, maxTokensPerItem: UNLIMITED }

export const BATCH_SIZE_RANGE = { min: 10, max: 200 } as const
export const RETRY_RANGE = { min: 1, max: 10 } as const

export function limitsFor(provider: ProviderName | undefined): ProviderLimits {
  return (provider !== undefined && LIMITS[provider]) || NO_LIMITS
}

/** Rough token count: providers tokenise code at about three characters per token, and rounding up keeps the estimate safe. */
export function estimateTokens(text: string): number {
  return Math.ceil(text.length / 3)
}

/** Cuts text so its estimated token count fits the limit. Only the embedding input is cut, never the stored chunk. */
export function truncateForEmbedding(text: string, maxTokens: number): string {
  if (estimateTokens(text) <= maxTokens) return text
  return text.slice(0, Math.floor(maxTokens * 3))
}

export function clampBatchSize(value: number): number {
  return clamp(value, BATCH_SIZE_RANGE.min, BATCH_SIZE_RANGE.max)
}

export function clampRetries(value: number): number {
  return clamp(value, RETRY_RANGE.min, RETRY_RANGE.max)
}

/** Default similarity cut-off per model, used when the caller gives no minScore. */
export function defaultMinScore(model: string): number {
  const name = model.toLowerCase()
  if (name.includes("codestral") || name.includes("nomic-embed")) return 0.3
  if (name.includes("gemini")) return 0.35
  return 0.4
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.trunc(value)))
}
