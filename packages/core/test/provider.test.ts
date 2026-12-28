import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Effect } from "effect"
import { ModelsDev } from "@yukioshi/core/models-dev"
import { Provider } from "@yukioshi/core/provider"
import { ProviderPackages } from "@yukioshi/core/provider-packages"
import { check } from "../script/provider-packages.js"

describe("Provider", () => {
  test("generated provider package registry matches @yukioshi/ai", async () => {
    expect(await check()).toEqual([])
  })

  test("derives auth, provider/api metadata, and legacy aliases from ProviderPackages", () => {
    expect(ProviderPackages.get("@yukioshi/ai/providers/google-vertex/transcriptions")?.auth).toBe("access-token")
    expect(ProviderPackages.usesAPIKeyAuth("@yukioshi/ai/providers/anthropic")).toBe(true)
    expect(ProviderPackages.usesAPIKeyAuth("@yukioshi/ai/providers/amazon-bedrock")).toBe(false)
    expect(ProviderPackages.usesAPIKeyAuth("@yukioshi/ai/providers/google-vertex/gemini")).toBe(false)
    expect(ProviderPackages.get("@yukioshi/ai/providers/openai-compatible-responses")?.api).toBe("responses")
    expect(ProviderPackages.load("@yukioshi/ai/providers/openai")).toBeFunction()
    expect(ProviderPackages.usesAPIKeyAuth("@yukioshi/ai/providers/google/images")).toBe(false)
  })

  test("bundles every native provider entrypoint that exports model()", async () => {
    const manifest = await Bun.file(path.join(import.meta.dir, "../../ai/package.json")).json()
    const entrypoints = await Promise.all(
      Object.keys(manifest.exports)
        .filter((key) => key.startsWith("./providers/"))
        .map(async (key) => {
          const specifier = `@yukioshi/ai${key.slice(1)}`
          const module = await import(specifier)
          return typeof module.model === "function" ? specifier : undefined
        }),
    )
    const packages = entrypoints.filter((specifier) => specifier !== undefined).toSorted()
    // Core keeps loading removed hyphenated paths mapped onto their replacement entrypoints.
    const legacy = ["@yukioshi/ai/providers/openai-compatible-responses"]

    expect(packages.filter((specifier) => !Provider.builtinPackages.has(specifier))).toEqual([])
    expect(Array.from(Provider.builtinPackages).toSorted()).toEqual([...packages, ...legacy].toSorted())
    for (const specifier of [...packages, ...legacy]) {
      const loaded = await Effect.runPromise(Provider.loadPackage(specifier))
      expect(loaded.model).toBeFunction()
    }
  })

  test("loads every @yukioshi/ai entrypoint core routes from the bundled models.dev snapshot", async () => {
    const snapshots = await Effect.runPromise(
      ModelsDev.decodeSnapshot(await Bun.file(path.join(import.meta.dir, "../src/models-dev/snapshot.txt")).text()),
    )
    // Only what routing keeps: models whose entrypoint this build can't load are skipped, not listed.
    const specifiers = new Set(
      snapshots
        .flatMap((snapshot) => [snapshot.info.package, ...snapshot.models.map((model) => model.package)])
        .filter((specifier): specifier is string => specifier?.startsWith("@yukioshi/ai/") === true),
    )

    expect([...specifiers].filter((specifier) => !Provider.builtinPackages.has(specifier)).toSorted()).toEqual([])
    for (const specifier of specifiers) {
      const loaded = await Effect.runPromise(Provider.loadPackage(specifier))
      expect(loaded.model).toBeFunction()
    }
  })

  test("keeps loading the hyphenated provider paths existing configs reference", async () => {
    for (const name of ["google-vertex-messages", "openai-compatible-responses"]) {
      const specifier = `@yukioshi/ai/providers/${name}`
      expect(Provider.builtinPackages.has(specifier)).toBe(true)
      const loaded = await Effect.runPromise(Provider.loadPackage(specifier))
      expect(loaded.model).toBeFunction()
    }
  })

  test("lets either SAP AI Core package build its own URL instead of using the catalog template", async () => {
    const catalog = await Bun.file(path.join(import.meta.dir, "plugin/fixtures/models-dev-reasoning.json")).text()
    const snapshots = await Effect.runPromise(ModelsDev.decodeSnapshot(catalog))
    const sap = snapshots.find((item) => item.info.id === "sap-ai-core")
    if (!sap) throw new Error("Missing SAP AI Core catalog entry")
    expect(sap.info.settings?.baseURL).toBeUndefined()
    for (const [id, packageName] of [
      ["gemini-2.5-flash", "@jerome-benoit/sap-ai-provider-v2"],
      ["amazon--nova-lite", "@jerome-benoit/sap-ai-provider"],
    ]) {
      const model = sap.models.find((item) => item.id === id)
      if (!model) throw new Error(`Missing SAP AI Core model ${id}`)
      expect(model.package ?? sap.info.package).toBe(Provider.aisdk(packageName))
      expect(model.settings?.baseURL).toBeUndefined()
    }
  })

  test("waits a minute for an answer, three for Gemini, unless the settings say otherwise", () => {
    for (const family of [undefined, "claude-sonnet", "gpt", "deepseek-flash"])
      expect(Provider.timeouts({}, family)).toEqual({
        timeout: undefined,
        headerTimeout: 60_000,
        chunkTimeout: 60_000,
      })
    expect(Provider.timeouts({}, "gemini-pro")).toMatchObject({ headerTimeout: 180_000, chunkTimeout: 180_000 })
    expect(Provider.timeouts({ headerTimeout: false, chunkTimeout: false }, "gemini")).toMatchObject({
      headerTimeout: false,
      chunkTimeout: false,
    })
    expect(Provider.timeouts({ headerTimeout: 600_000, chunkTimeout: "soon" })).toMatchObject({
      headerTimeout: 600_000,
      chunkTimeout: 60_000,
    })
  })

  test("passes flat settings to native packages without Core settings", () => {
    expect(
      Provider.nativeSettings({
        apiKey: "secret",
        reasoningEffort: "high",
        chunkTimeout: 1000,
        compaction: { type: "native" },
        cache: { ttl: "1h" },
        encoding: "gzip",
        transport: "websocket",
      }),
    ).toEqual({
      apiKey: "secret",
      reasoningEffort: "high",
    })
  })

  test("inherits shared and loose settings without provider-only policies", () => {
    expect(
      Provider.modelSettings({
        timeout: 60_000,
        chunkTimeout: 30_000,
        transport: "websocket",
        compaction: { type: "native" },
        reasoningEffort: "high",
      }),
    ).toEqual({
      compaction: { type: "native" },
      reasoningEffort: "high",
    })
  })
})
