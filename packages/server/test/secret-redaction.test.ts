import fs from "node:fs/promises"
import path from "node:path"
import { expect } from "bun:test"
import { Effect } from "effect"
import { tmpdir } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { startServer } from "./fixture/server"

const providerID = "secret-redaction-test"
const apiKey = "provider-api-key-C1-item-4-0123456789"
const token = "provider-token-C1-item-4-abcdefghij"

it.live("masks provider credentials from config and provider responses", () =>
  Effect.gen(function* () {
    const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-secret-redaction-")))
    const global = path.join(tmp.path, "global")
    const project = path.join(tmp.path, "project")
    yield* Effect.promise(() =>
      Promise.all([fs.mkdir(global, { recursive: true }), fs.mkdir(project, { recursive: true })]),
    )
    yield* Effect.promise(() =>
      fs.writeFile(
        path.join(global, "opencode.jsonc"),
        JSON.stringify({
          provider: {
            [providerID]: {
              name: "Secret redaction test provider",
              npm: "@ai-sdk/openai-compatible",
              api: "http://127.0.0.1:1/v1",
              options: {
                apiKey,
                token,
                headers: { Authorization: `Bearer ${token}`, "X-Trace": "public-header" },
              },
              models: { "secret-redaction-model": { name: "Secret redaction test model" } },
            },
          },
        }),
      ),
    )
    const server = yield* startServer(global)
    for (const endpoint of ["/api/config", "/api/provider"]) {
      const url = new URL(endpoint, server.base)
      url.searchParams.set("location[directory]", project)
      const response = yield* Effect.promise(() => fetch(url, { headers: server.headers }))
      expect(response.status).toBe(200)
      const text = yield* Effect.promise(() => response.text())
      if (endpoint === "/api/config") {
        expect(text).toContain(providerID)
        expect(text).toContain("[REDACTED:provider-key]")
      }
      expect(text).not.toContain(apiKey)
      expect(text).not.toContain(token)
    }
  }),
  60_000,
)
