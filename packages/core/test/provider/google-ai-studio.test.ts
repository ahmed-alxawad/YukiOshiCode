import { expect, test } from "bun:test"
import { ProviderPlugins } from "../../src/plugin/provider"
import {
  GOOGLE_AI_STUDIO_BASE_URL,
  GOOGLE_AI_STUDIO_ENV,
  googleAIStudioModels,
} from "../../src/plugin/provider/google-ai-studio"

test("the Google AI Studio preset reads the three key names of the fork", () => {
  expect([...GOOGLE_AI_STUDIO_ENV]).toEqual(["GOOGLE_API_KEY", "GEMINI_API_KEY", "YUKIOSHI_API_KEY"])
  expect(GOOGLE_AI_STUDIO_BASE_URL).toBe("https://generativelanguage.googleapis.com/v1beta/openai/")
})

test("the preset serves the Google catalog's models under its own provider id", () => {
  const source = [
    { id: "gemini-2.5-flash", modelID: "gemini-2.5-flash", providerID: "google", name: "Gemini", package: "@yukioshi/ai/providers/google" },
  ] as never
  const [model] = googleAIStudioModels(source) as unknown as { id: string; providerID: string; package?: string }[]
  expect(model?.id).toBe("gemini-2.5-flash")
  expect(model?.providerID).toBe("google-ai-studio")
  expect(model?.package).toBeUndefined()
})

test("the preset plugin is part of the provider plugins", () => {
  expect(ProviderPlugins.some((plugin) => plugin.id === "opencode.provider.google-ai-studio")).toBe(true)
})
