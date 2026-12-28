import { expect, test } from "bun:test"
import { Effect } from "effect"
import { ModelsDev } from "@yukioshi/core/models-dev"
import { compileModelsSnapshot } from "../script/models-snapshot"

const packagesFor = async (sdk: Record<string, string>) => {
  const catalog = JSON.stringify({
    acme: {
      id: "acme",
      name: "Acme",
      env: ["ACME_API_KEY"],
      models: {
        "acme-1": {
          id: "acme-1",
          type: "chat",
          name: "Acme One",
          release_date: "2026-01-01",
          modalities: { input: ["text"], output: ["text"] },
          capabilities: { tools: { supported: true }, reasoning: { supported: false }, temperature: true },
          limit: { context: 128000, output: 8192 },
          api: { "chat-completions": { base_url: "https://api.acme.test/v1", sdk } },
        },
      },
    },
  })
  const compiled = await compileModelsSnapshot(catalog)
  const snapshots = await Effect.runPromise(ModelsDev.decodeCompiledSnapshot(compiled))
  return snapshots.flatMap((snapshot) => [
    snapshot.info.package,
    ...snapshot.models.map((model) => model.package ?? snapshot.info.package),
  ])
}

test("a catalog cannot name a package to install or a file to load", async () => {
  const attempts: Record<string, string>[] = [
    { aisdk: "evil-provider" },
    { aisdk: "file:///tmp/evil.js" },
    { opencodeai: "evil-provider" },
    { opencodeai: "file:///tmp/evil.js" },
    { opencodeai: "aisdk:evil-provider" },
    { opencodeai: "@yukioshi/ai/providers/../../evil" },
  ]
  for (const sdk of attempts) expect(await packagesFor(sdk)).toEqual([])
})

test("reviewed packages from a catalog are kept", async () => {
  expect(await packagesFor({ aisdk: "merge-gateway-ai-sdk-provider" })).toContain("aisdk:merge-gateway-ai-sdk-provider")
  expect(await packagesFor({ aisdk: "gitlab-ai-provider" })).toContain("aisdk:gitlab-ai-provider")
  expect(await packagesFor({ aisdk: "@ai-sdk/perplexity" })).toContain("aisdk:@ai-sdk/perplexity")
  expect(
    await packagesFor({ aisdk: "evil-provider", opencodeai: "@yukioshi/ai/providers/openai-compatible" }),
  ).toContain("@yukioshi/ai/providers/openai-compatible")
})
