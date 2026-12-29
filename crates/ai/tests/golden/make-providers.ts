// Records what the TypeScript providers build from their settings, for the Rust providers to match.
// Run from the repository root:  bun crates/ai/tests/golden/make-providers.ts
// Writes crates/ai/tests/golden/providers.json. Every key is made up and nothing leaves the computer;
// the environment is only the map each case passes, never the real one.
import { writeFileSync } from "node:fs"
import path from "node:path"
import { internal } from "../../../../packages/ai/src/api-internal.ts"
import { Auth } from "../../../../packages/ai/src/route/auth.ts"
import { resolve } from "../../../../packages/ai/src/route/credential.ts"
import * as Anthropic from "../../../../packages/ai/src/providers/anthropic.ts"
import * as AnthropicCompatible from "../../../../packages/ai/src/providers/anthropic-compatible.ts"
import * as OpenAI from "../../../../packages/ai/src/providers/openai.ts"
import * as OpenAICompatible from "../../../../packages/ai/src/providers/openai-compatible.ts"
import * as Google from "../../../../packages/ai/src/providers/google.ts"

const here = import.meta.dir
const out = path.join(here, "providers.json")
// The package's own `effect` is the one the providers use; it is resolved from the package, not from here.
const pkg = path.resolve(here, "../../../../packages/ai")
const { ConfigProvider, Effect } = await import(Bun.resolveSync("effect", pkg))
const { Headers } = await import(Bun.resolveSync("effect/http", pkg))

const providers: Record<string, (settings: any) => any> = {
  anthropic: (s) => Anthropic.anthropic(s),
  "anthropic-compatible": (s) => AnthropicCompatible.anthropicCompatible(s),
  openai: (s) => OpenAI.openai(s),
  "openai-compatible": (s) => OpenAICompatible.openaiCompatible(s),
  google: (s) => Google.google(s),
}

type Case = {
  readonly name: string
  readonly provider: keyof typeof providers
  readonly settings?: Record<string, unknown>
  readonly env?: Record<string, string>
  readonly model: string
  readonly definition?: Record<string, unknown>
}

const BASE = "http://127.0.0.1:9/v1"
const KEY_MARK = "<key>"
const plain = (value: unknown) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)))

const renderPath = (api: any, id: string) => {
  const part = api.path
  return typeof part === "function" ? part({ request: { model: { id } }, body: {} }) : part
}

const errorOf = (error: any) => ({ tag: error?.reason?._tag, message: error?.message })

const describeModel = (model: any) => {
  const api = internal(model.api)
  return plain({
    id: model.id,
    provider: model.provider,
    api: model.api.name,
    metadataKey: model.api.metadataKey,
    protocol: api.protocol?.id ?? api.name,
    baseURL: typeof model.api.baseURL === "string" ? model.api.baseURL : undefined,
    path: renderPath(api, String(model.id)),
    // The view hides `query`; the requests send the internal API's query, so that is what is recorded.
    query: api.query,
    options: model.options,
    capabilities: model.capabilities,
    compatibility: model.compatibility,
    limits: model.limits,
  })
}

const renderedUrl = (model: any) => {
  const base = model.api.baseURL
  if (typeof base !== "string") return undefined
  const url = new URL(base.replace(/\/+$/, "") + renderPath(internal(model.api), String(model.id)))
  for (const [key, value] of Object.entries(internal(model.api).query ?? {})) url.searchParams.set(key, String(value))
  return url.toString()
}

const withEnv = (env: Record<string, string>) => Effect.provide(ConfigProvider.layer(ConfigProvider.fromEnv({ env })))

// Headers the credential sets, with the key itself replaced by a marker.
const authHeaders = (model: any, secrets: ReadonlyArray<string>, env: Record<string, string>) => {
  const input = { request: {}, method: "POST" as const, url: "http://127.0.0.1:9/v1/x", body: "{}", headers: Headers.fromInput({}) }
  const program = Auth.toEffect(resolve(internal(model.api).auth, model.auth))(input as any).pipe(withEnv(env))
  return Effect.runSync(
    Effect.match(program, {
      onFailure: (error: any) => ({ error: errorOf(error) }),
      onSuccess: (headers: Record<string, string>) => ({
        headers: Object.fromEntries(
          Object.entries(headers).map(([name, value]) => [
            name,
            secrets.reduce((text, secret) => (secret === "" ? text : text.split(secret).join(KEY_MARK)), value as string),
          ]),
        ),
      }),
    }),
  )
}

const run = (c: Case) => {
  const env = c.env ?? {}
  const settings = { ...(c.settings ?? {}) } as any
  const secrets = [settings.apiKey, settings.authToken, ...Object.values(env)].filter(
    (value): value is string => typeof value === "string",
  )
  let model: any
  try {
    model = providers[c.provider](settings).model(c.model, c.definition)
  } catch (error) {
    return { name: c.name, provider: c.provider, settings: c.settings, env, model: c.model, error: errorOf(error) }
  }
  if (model.api.baseURL !== undefined && typeof model.api.baseURL !== "string") {
    const error = Effect.runSync(Effect.flip(model.api.baseURL))
    return { name: c.name, provider: c.provider, settings: c.settings, env, model: c.model, error: errorOf(error) }
  }
  return {
    name: c.name,
    provider: c.provider,
    settings: c.settings,
    env,
    model: c.model,
    definition: c.definition,
    output: {
      model: describeModel(model),
      url: renderedUrl(model),
      auth: authHeaders(model, secrets, env),
    },
  }
}

const cases: Array<Case> = [
  { name: "anthropic-bundled-default", provider: "anthropic", settings: { apiKey: "sk-ant-made-up-1" }, model: "claude-haiku-4-5" },
  { name: "anthropic-unbundled", provider: "anthropic", settings: { apiKey: "sk-ant-made-up-2" }, model: "claude-local" },
  { name: "anthropic-auth-token", provider: "anthropic", settings: { authToken: "tok-made-up-3" }, model: "claude-haiku-4-5" },
  { name: "anthropic-env-key", provider: "anthropic", env: { ANTHROPIC_API_KEY: "env-made-up-4" }, model: "claude-haiku-4-5" },
  { name: "anthropic-env-missing", provider: "anthropic", env: {}, model: "claude-haiku-4-5" },
  { name: "anthropic-keyless", provider: "anthropic", settings: { apiKey: false }, model: "claude-haiku-4-5" },
  { name: "anthropic-token-beats-env", provider: "anthropic", settings: { authToken: "tok-made-up-5" }, env: { ANTHROPIC_API_KEY: "env-made-up-5" }, model: "claude-haiku-4-5" },
  { name: "anthropic-empty-key-reads-env", provider: "anthropic", settings: { apiKey: "" }, env: { ANTHROPIC_API_KEY: "env-made-up-6" }, model: "claude-local" },
  { name: "anthropic-key-and-token", provider: "anthropic", settings: { apiKey: "sk-ant-made-up-7", authToken: "tok-made-up-7" }, model: "claude-local" },
  { name: "anthropic-settings-headers-body-native", provider: "anthropic", settings: { apiKey: "sk-ant-made-up-8", headers: { "x-source": "golden" }, body: { extra: true }, native: { metadata: { user: "u-made-up" } }, thinkingBudget: 1024 }, model: "claude-local" },
  { name: "anthropic-compatible-token", provider: "anthropic-compatible", settings: { baseURL: "https://compat.test/v1", authToken: "compat-made-up-1" }, model: "claude-local" },
  { name: "anthropic-compatible-key", provider: "anthropic-compatible", settings: { baseURL: "https://compat.test/v1", apiKey: "compat-made-up-2" }, model: "claude-local" },
  { name: "anthropic-compatible-no-base-url", provider: "anthropic-compatible", settings: { apiKey: "compat-made-up-3" }, model: "claude-local" },
  { name: "openai-responses-default-gpt5", provider: "openai", settings: { apiKey: "sk-made-up-openai-1" }, model: "gpt-5.4" },
  { name: "openai-responses-unknown-model", provider: "openai", settings: { apiKey: "sk-made-up-openai-2" }, model: "unknown-model" },
  { name: "openai-responses-gpt5-chat-excluded", provider: "openai", settings: { apiKey: "sk-made-up-openai-3" }, model: "gpt-5-chat-latest" },
  { name: "openai-chat-explicit", provider: "openai", settings: { apiKey: "sk-made-up-openai-4" }, model: "gpt-5.4", definition: { api: "chat-completions" } },
  { name: "openai-organization-project-headers", provider: "openai", settings: { apiKey: "sk-made-up-openai-5", organization: "org-made-up", project: "proj-made-up", headers: { "x-trace": "golden" } }, model: "gpt-4o" },
  { name: "openai-query-params-and-body", provider: "openai", settings: { apiKey: "sk-made-up-openai-6", queryParams: { "api-version": "2026-01-01" }, body: { extra: 1 } }, model: "gpt-4o" },
  { name: "openai-native-overrides", provider: "openai", settings: { apiKey: "sk-made-up-openai-7", native: { reasoningEffort: "high", store: true } }, model: "gpt-5.4" },
  { name: "openai-env-key", provider: "openai", env: { OPENAI_API_KEY: "env-made-up-openai-8" }, model: "gpt-5.4" },
  { name: "openai-env-missing", provider: "openai", env: {}, model: "gpt-5.4" },
  { name: "openai-keyless", provider: "openai", settings: { apiKey: false }, model: "gpt-5.4" },
  { name: "openai-base-url-trailing-slash", provider: "openai", settings: { apiKey: "sk-made-up-openai-9", baseURL: "https://proxy.test/v1/" }, model: "gpt-5.4" },
  { name: "openai-custom-definition", provider: "openai", settings: { apiKey: "sk-made-up-openai-10" }, model: "gpt-custom", definition: { api: "chat-completions", capabilities: { tools: { supported: true } }, limits: { context: 1000, output: 100 } } },
  { name: "compatible-chat-default", provider: "openai-compatible", settings: { apiKey: "compat-made-up-4", baseURL: BASE }, model: "local" },
  { name: "compatible-provider-setting", provider: "openai-compatible", settings: { apiKey: "compat-made-up-5", baseURL: BASE, provider: "my-host" }, model: "local" },
  { name: "compatible-responses", provider: "openai-compatible", settings: { apiKey: "compat-made-up-6", baseURL: BASE }, model: "local", definition: { api: "responses" } },
  { name: "compatible-keyless-headers", provider: "openai-compatible", settings: { apiKey: false, baseURL: BASE, headers: { "x-gateway-token": "t-made-up" } }, model: "local" },
  { name: "compatible-no-key", provider: "openai-compatible", settings: { baseURL: BASE }, env: {}, model: "local" },
  { name: "compatible-no-base-url", provider: "openai-compatible", settings: { apiKey: "compat-made-up-7" }, model: "local" },
  { name: "google-default", provider: "google", settings: { apiKey: "google-made-up-1" }, model: "gemini-3.5-flash" },
  { name: "google-env-first-set", provider: "google", env: { GEMINI_API_KEY: "gemini-made-up-2", GOOGLE_API_KEY: "google-made-up-2" }, model: "gemini-3.5-flash" },
  { name: "google-env-generative-first", provider: "google", env: { GOOGLE_GENERATIVE_AI_API_KEY: "generative-made-up-3", GEMINI_API_KEY: "gemini-made-up-3" }, model: "gemini-3.5-flash" },
  { name: "google-env-missing", provider: "google", env: {}, model: "gemini-3.5-flash" },
]

const results = cases.map(run)
writeFileSync(out, JSON.stringify({ cases: results }, null, 1) + "\n")
console.log(`wrote ${results.length} cases to ${out}`)
