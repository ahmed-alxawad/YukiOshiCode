import { expect } from "bun:test"
import { Effect } from "effect"
import { Model } from "@yukioshi/core/model"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHost } from "@yukioshi/core/plugin/host"
import { GoogleAIStudioPlugin } from "@yukioshi/core/plugin/provider/google-ai-studio"
import { Provider } from "@yukioshi/core/provider"
import { withEnv } from "../fixture/env"
import { testEffect } from "../lib/effect"
import { PluginTestLayer } from "../plugin/fixture"

const it = testEffect(PluginTestLayer)

it.effect("YUKIOSHI_API_KEY alone makes the google-ai-studio models available", () =>
  withEnv({ GOOGLE_API_KEY: undefined, GEMINI_API_KEY: undefined, YUKIOSHI_API_KEY: "test-key" }, () =>
    Effect.gen(function* () {
      const providers = yield* Provider.Service
      // Stands in for the Google catalog from models.dev.
      yield* providers.transform((draft) => {
        draft.update(Provider.ID.make("google"), () => {})
        draft.models.update(Provider.ID.make("google"), Model.ID.make("gemini-2.5-flash"), () => {})
      })
      const plugin = yield* Plugin.Service
      yield* GoogleAIStudioPlugin.effect(yield* PluginHost.make(plugin, "test"))

      const models = yield* (yield* Model.Service).available()
      expect(models.filter((model) => model.providerID === "google-ai-studio").map((model) => String(model.id))).toEqual(
        ["gemini-2.5-flash"],
      )
    }),
  ),
)
