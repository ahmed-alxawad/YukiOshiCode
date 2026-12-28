import { describe, expect } from "bun:test"
import { ai, AI } from "@yukioshi/ai/effect"
import { AISDK } from "@yukioshi/core/aisdk"
import { Config } from "@yukioshi/core/config"
import { Identity } from "@yukioshi/core/identity"
import { Integration } from "@yukioshi/core/integration"
import { Model } from "@yukioshi/core/model"
import { ModelResolver } from "@yukioshi/core/model-resolver"
import { Provider } from "@yukioshi/core/provider"
import { ConfigFallback } from "@yukioshi/schema/config/fallback"
import { Document, Info } from "@yukioshi/schema/config"
import { Npm } from "@yukioshi/util/npm"
import { Effect, Layer, Stream } from "effect"
import { FetchHttpClient } from "effect/http"
import { it } from "../lib/effect"

const keys = ["sk-first-key-000000", "sk-second-key-00000"]

// Answers 429 to the first key and records the Authorization header of every request.
const stub = (seen: string[]) =>
  Object.assign(
    async (input: string | URL | Request, init?: RequestInit) => {
      const authorization = (input instanceof Request ? new Request(input, init) : new Request(String(input), init)).headers.get("authorization") ?? ""
      seen.push(authorization)
      return authorization.includes(keys[0]!)
        ? new Response("rate limited", { status: 429 })
        : new Response("bad request", { status: 400 })
    },
    { preconnect: () => {} },
  )

const run = (fallback: ConfigFallback.Info | undefined) =>
  Effect.gen(function* () {
    const seen: string[] = []
    const provider = Provider.Info.make({
      ...Provider.Info.empty(Provider.ID.make("acme")),
      activation: "enabled",
      package: "@yukioshi/ai/providers/openai-compatible",
      settings: { baseURL: "https://acme.invalid/v1", apiKeys: keys },
    })
    const info = Model.Info.make({
      ...Model.Info.default(provider.id, Model.ID.make("chat")),
      package: provider.package,
      settings: provider.settings,
    })
    // Stands in for the network.
    yield* Effect.acquireRelease(
      Effect.sync(() => {
        const real = globalThis.fetch
        globalThis.fetch = stub(seen) as typeof fetch
        return real
      }),
      (real) => Effect.sync(() => void (globalThis.fetch = real)),
    )
    const layer = ModelResolver.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          Layer.mock(Provider.Service, { get: () => Effect.succeed(provider) }),
          Layer.mock(Model.Service, {}),
          Layer.mock(Integration.Service, { connection: { active: () => Effect.succeed(undefined) } } as never),
          Layer.mock(Identity.Service, { headers: (headers) => Effect.succeed(headers) }),
          Layer.mock(Npm.Service, {}),
          Layer.mock(AISDK.Service, {} as never),
          Layer.mock(Config.Service, {
            entries: () =>
              Effect.succeed([new Document({ type: "document", info: new Info(fallback ? { fallback } : {}) })]),
          }),
        ),
      ),
    )
    yield* Effect.gen(function* () {
      const resolver = yield* ModelResolver.Service
      // Two resolves, as two steps of a turn make them.
      for (const prompt of ["one", "two"]) {
        const resolved = yield* resolver.resolveModel(info)
        const llm = yield* AI.Service
        yield* llm
          .stream(ai.request({ model: resolved.model, prompt, http: { fetch: resolved.fetch ?? globalThis.fetch } }))
          .pipe(Stream.runDrain, Effect.ignore)
      }
    }).pipe(Effect.provide(layer), Effect.provide(AI.layer.pipe(Layer.provide(FetchHttpClient.layer))))
    return seen.map((header) => keys.findIndex((key) => header.includes(key)))
  })

describe("key rotation through the model resolver", () => {
  it.effect("moves to the next key and stays there when the model is resolved again", () =>
    Effect.gen(function* () {
      expect(yield* run(new ConfigFallback.Info({ enabled: true }))).toEqual([0, 1, 1])
    }),
  )

  it.effect("uses the first listed key only while fallback or rotate_keys is off", () =>
    Effect.gen(function* () {
      expect(yield* run(undefined)).toEqual([0, 0])
      expect(yield* run(new ConfigFallback.Info({ enabled: true, rotate_keys: false }))).toEqual([0, 0])
    }),
  )
})
