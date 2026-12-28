import { z } from "zod"
import type { OpenCodeSearchConfig } from "./index"
import { normalizeExtensions } from "./scan"
import type { ProviderName } from "./types"

export { refusedRoot } from "./scan"

const PROVIDERS = [
  "openai",
  "ollama",
  "openai-compatible",
  "gemini",
  "mistral",
  "vercel-ai-gateway",
  "bedrock",
  "openrouter",
  "voyage",
] as const satisfies readonly ProviderName[]

const positiveInt = z.number().int().positive()

/** Strict: unknown keys are rejected so typos in the user's config are reported, not ignored. */
const apiKeySection = z.object({ apiKey: z.string().optional() }).strict()

export const IndexingConfig = z
  .object({
    enabled: z.boolean().optional(),
    provider: z.enum(PROVIDERS).optional(),
    model: z.string().nullable().optional(),
    dimension: positiveInt.nullable().optional(),
    vectorStore: z.enum(["lancedb", "qdrant"]).optional(),
    searchMinScore: z.number().min(0).max(1).optional(),
    searchMaxResults: positiveInt.optional(),
    embeddingBatchSize: positiveInt.optional(),
    scannerMaxBatchRetries: positiveInt.optional(),
    // Normalising here means every caller sees the same extension list the scanner uses.
    fileExtensions: z
      .array(z.string())
      .min(1)
      .transform((list) => normalizeExtensions(list))
      .refine((list) => list.length > 0, "fileExtensions must contain at least one extension")
      .optional(),
    openai: apiKeySection.optional(),
    ollama: z.object({ baseUrl: z.string().optional() }).strict().optional(),
    "openai-compatible": z
      .object({ baseUrl: z.string().optional(), apiKey: z.string().optional() })
      .strict()
      .optional(),
    gemini: apiKeySection.optional(),
    mistral: apiKeySection.optional(),
    "vercel-ai-gateway": apiKeySection.optional(),
    bedrock: z.object({ region: z.string().optional(), profile: z.string().optional() }).strict().optional(),
    openrouter: z
      .object({ apiKey: z.string().optional(), specificProvider: z.string().optional() })
      .strict()
      .optional(),
    voyage: apiKeySection.optional(),
    qdrant: z.object({ url: z.string().optional(), apiKey: z.string().optional() }).strict().optional(),
    lancedb: z.object({ directory: z.string().optional() }).strict().optional(),
  })
  .strict()

export type IndexingConfig = z.infer<typeof IndexingConfig>

/** The embedder and store options, without the per-workspace fields the caller supplies. */
export type OpenOptions = Omit<OpenCodeSearchConfig, "root" | "storageDir">

export type OpenResult = { configured: true; options: OpenOptions } | { configured: false; reason: string }

/** The per-provider fields that a provider section can supply. */
interface ProviderSettings {
  apiKey?: string
  baseUrl?: string
  region?: string
  profile?: string
  specificProvider?: string
}

/**
 * What each provider cannot work without. Providers not listed have a default endpoint
 * (Ollama, Bedrock) or use no key, so nothing is required beyond the model default.
 */
const REQUIRED_FIELDS: Partial<Record<ProviderName, { field: "apiKey" | "baseUrl" | "model"; label: string }[]>> = {
  openai: [{ field: "apiKey", label: "OpenAI API key (indexing.openai.apiKey)" }],
  "openai-compatible": [
    { field: "baseUrl", label: "base URL (indexing.openai-compatible.baseUrl)" },
    // This provider has no default model, so the user must name one.
    { field: "model", label: "model (indexing.model)" },
  ],
  gemini: [{ field: "apiKey", label: "Gemini API key (indexing.gemini.apiKey)" }],
  mistral: [{ field: "apiKey", label: "Mistral API key (indexing.mistral.apiKey)" }],
  "vercel-ai-gateway": [{ field: "apiKey", label: "Vercel AI Gateway API key (indexing.vercel-ai-gateway.apiKey)" }],
  openrouter: [{ field: "apiKey", label: "OpenRouter API key (indexing.openrouter.apiKey)" }],
  voyage: [{ field: "apiKey", label: "Voyage API key (indexing.voyage.apiKey)" }],
}

/**
 * Maps the chosen provider's own section onto the embedder fields. Only that section is read,
 * so a key stored for another provider never leaks into the request.
 */
function providerSettings(config: IndexingConfig, provider: ProviderName): ProviderSettings {
  switch (provider) {
    case "openai":
      return { apiKey: config.openai?.apiKey }
    case "ollama":
      return { baseUrl: config.ollama?.baseUrl }
    case "openai-compatible":
      return { apiKey: config["openai-compatible"]?.apiKey, baseUrl: config["openai-compatible"]?.baseUrl }
    case "gemini":
      return { apiKey: config.gemini?.apiKey }
    case "mistral":
      return { apiKey: config.mistral?.apiKey }
    case "vercel-ai-gateway":
      return { apiKey: config["vercel-ai-gateway"]?.apiKey }
    case "bedrock":
      return { region: config.bedrock?.region, profile: config.bedrock?.profile }
    case "openrouter":
      return { apiKey: config.openrouter?.apiKey, specificProvider: config.openrouter?.specificProvider }
    case "voyage":
      return { apiKey: config.voyage?.apiKey }
  }
}

/** Returns the first missing requirement as a plain sentence, or undefined when all are set. */
function missingRequirement(provider: ProviderName, settings: ProviderSettings, model: string | undefined) {
  const values: Record<"apiKey" | "baseUrl" | "model", string | undefined> = {
    apiKey: settings.apiKey,
    baseUrl: settings.baseUrl,
    model,
  }
  const missing = (REQUIRED_FIELDS[provider] ?? []).find((requirement) => !values[requirement.field])
  return missing === undefined ? undefined : `Indexing needs a ${missing.label} for provider ${provider}.`
}

/**
 * Turns a parsed config into embedder and store options. Unset values stay undefined so the
 * engine applies its own defaults. The reason never includes a secret value.
 */
export function openOptions(config: IndexingConfig): OpenResult {
  const provider: ProviderName = config.provider ?? "openai"
  const model = config.model ?? undefined
  const settings = providerSettings(config, provider)
  const reason = missingRequirement(provider, settings, model)
  if (reason !== undefined) return { configured: false, reason }

  return {
    configured: true,
    options: {
      provider,
      model,
      apiKey: settings.apiKey,
      baseUrl: settings.baseUrl,
      region: settings.region,
      profile: settings.profile,
      specificProvider: settings.specificProvider,
      dimension: config.dimension ?? undefined,
      vectorStore: config.vectorStore,
      lancedb: config.lancedb,
      qdrant: config.qdrant,
      extensions: config.fileExtensions,
      batchSize: config.embeddingBatchSize,
      retries: config.scannerMaxBatchRetries,
      minScore: config.searchMinScore,
      maxResults: config.searchMaxResults,
    },
  }
}
