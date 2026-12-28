import { BedrockRuntimeClient, InvokeModelCommand } from "@aws-sdk/client-bedrock-runtime"
import type { Embedder, EmbedPurpose } from "../types"
import { checkVectors, isRecord } from "./http"

/** The only client method used, so tests can pass a fake without the AWS SDK. */
export interface BedrockClient {
  send(command: InvokeModelCommand): Promise<{ body?: Uint8Array }>
}

export interface BedrockOptions {
  model: string
  region?: string
  profile?: string
  client?: BedrockClient
}

const LABEL = "bedrock"

export function createBedrockEmbedder(options: BedrockOptions): Embedder {
  const family = familyOf(options.model)
  const client = options.client ?? new BedrockRuntimeClient(clientConfig(options))
  return {
    model: options.model,
    async embed(texts: string[], purpose: EmbedPurpose): Promise<number[][]> {
      if (texts.length === 0) return []
      if (family === "titan") return embedTitan(client, options.model, texts)
      return embedCohere(client, options.model, texts, purpose)
    },
  }
}

function clientConfig(options: BedrockOptions): { region?: string; profile?: string } {
  return {
    ...(options.region ? { region: options.region } : {}),
    ...(options.profile ? { profile: options.profile } : {}),
  }
}

function familyOf(model: string): "titan" | "cohere" {
  if (model.startsWith("amazon.titan-embed")) return "titan"
  if (model.startsWith("cohere.embed")) return "cohere"
  throw new Error(`Unsupported Bedrock embedding model: ${model}`)
}

/** Titan accepts one text per request, so the vectors are gathered one call at a time. */
async function embedTitan(client: BedrockClient, modelId: string, texts: string[]): Promise<number[][]> {
  const vectors: unknown[] = []
  for (const text of texts) {
    const body = await invoke(client, modelId, { inputText: text })
    vectors.push(isRecord(body) ? body.embedding : undefined)
  }
  return checkVectors(LABEL, vectors, texts.length)
}

async function embedCohere(
  client: BedrockClient,
  modelId: string,
  texts: string[],
  purpose: EmbedPurpose,
): Promise<number[][]> {
  const inputType = purpose === "query" ? "search_query" : "search_document"
  const body = await invoke(client, modelId, { texts, input_type: inputType })
  return checkVectors(LABEL, isRecord(body) ? body.embeddings : undefined, texts.length)
}

async function invoke(client: BedrockClient, modelId: string, payload: unknown): Promise<unknown> {
  const command = new InvokeModelCommand({
    modelId,
    contentType: "application/json",
    accept: "application/json",
    body: JSON.stringify(payload),
  })
  const response = await client.send(command)
  if (!response.body) throw new Error(`${LABEL} returned an empty body`)
  try {
    return JSON.parse(new TextDecoder().decode(response.body))
  } catch (error) {
    throw new Error(`${LABEL} returned a body that is not JSON`, { cause: error })
  }
}
