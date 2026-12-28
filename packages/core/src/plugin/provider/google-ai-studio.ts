import { Effect } from "effect"
import { define } from "@yukioshi/plugin/effect/plugin"
import { Credential } from "../../credential.js"
import { Integration } from "../../integration.js"
import type { Model } from "../../model.js"
import { Provider } from "../../provider.js"

// Gemini through Google AI Studio's OpenAI-compatible endpoint, as the fork's preset: the key can come from
// GOOGLE_API_KEY, GEMINI_API_KEY or YUKIOSHI_API_KEY, and the models are the Google catalog's.
export const GOOGLE_AI_STUDIO_BASE_URL = "https://generativelanguage.googleapis.com/v1beta/openai/"
export const GOOGLE_AI_STUDIO_ENV = ["GOOGLE_API_KEY", "GEMINI_API_KEY", "YUKIOSHI_API_KEY"] as const
const providerID = Provider.ID.make("google-ai-studio")
const sourceID = Provider.ID.make("google")
const presetIntegrationID = Integration.ID.make("google-ai-studio")
const AI_STUDIO_KEYS_URL = "https://aistudio.google.com/apikey"
const GEMINI_MODELS_URL = "https://generativelanguage.googleapis.com/v1beta/models"
const compatiblePackage = "@yukioshi/ai/providers/openai-compatible"

/** The preset's models: the Google catalog's, served by the OpenAI-compatible endpoint. */
export function googleAIStudioModels(source: readonly Model.Info[]): Model.Info[] {
  return source.map((model) => {
    const { package: _package, ...rest } = model as Model.Info & { package?: string }
    return { ...rest, providerID }
  })
}

/**
 * Asks Google whether the key works, so a mistyped key fails at sign-in rather than on the first message. Only a clear
 * rejection counts: when Google cannot be reached, the key is kept.
 */
const keyRejected = (key: string) =>
  Effect.tryPromise(() =>
    fetch(`${GEMINI_MODELS_URL}?pageSize=1`, {
      headers: { "x-goog-api-key": key },
      signal: AbortSignal.timeout(10_000),
    }),
  ).pipe(
    Effect.map((response) => [400, 401, 403].includes(response.status)),
    Effect.orElseSucceed(() => false),
  )

// Gemini sign-in through Google AI Studio, with no Google OAuth client: YukiOshi never opens a browser for it. It shows
// the link, the user opens it on any device, and pastes back the key.
const signIn = {
  integrationID: Integration.ID.make("google"),
  method: {
    id: Integration.MethodID.make("ai-studio"),
    type: "oauth" as const,
    label: "Sign in with Google AI Studio (free and paid)",
  },
  authorize: () =>
    Effect.succeed({
      mode: "code" as const,
      url: AI_STUDIO_KEYS_URL,
      instructions:
        "Open this link on any device, sign in with your Google account, click Create API key (the free tier needs no billing), then paste the key here.",
      callback: (code: string) =>
        Effect.gen(function* () {
          const key = code.trim()
          if (!key || (yield* keyRejected(key))) return yield* Effect.fail(new Error("Google did not accept this key"))
          return Credential.Key.make({ type: "key", key })
        }),
    }),
}

export const GoogleAIStudioPlugin = define({
  id: "yukioshi.provider.google-ai-studio",
  effect: Effect.fn(function* (ctx) {
    yield* ctx.integration.transform((integrations) => {
      integrations.method.update(signIn)
      integrations.method.update({
        integrationID: Integration.ID.make("google"),
        method: { type: "key", label: "Enter an existing Gemini API key" },
      })
      integrations.update(presetIntegrationID, (integration) => (integration.name = "Google AI Studio"))
      integrations.method.update({ integrationID: presetIntegrationID, method: { type: "key" } })
      integrations.method.update({
        integrationID: presetIntegrationID,
        method: { type: "env", names: [...GOOGLE_AI_STUDIO_ENV] },
      })
    })
    yield* ctx.provider.transform((evt) => {
      if (evt.get(providerID)) return
      const source = evt.get(sourceID)
      if (!source) return
      evt.add({
        info: {
          id: providerID,
          name: "Google AI Studio",
          activation: "auto",
          package: compatiblePackage,
          integrationID: presetIntegrationID,
          settings: { baseURL: GOOGLE_AI_STUDIO_BASE_URL },
        },
        models: googleAIStudioModels(Array.from(source.models.values())),
      })
    })
  }),
})
