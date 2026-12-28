import fs from "node:fs/promises"
import path from "node:path"
import { expect } from "bun:test"
import { Effect } from "effect"
import { tmpdir } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { startServer } from "./fixture/server"

const header = `Bearer ${"h".repeat(32)}`
const environment = `env-${"e".repeat(32)}`

it.live("masks MCP headers and environment values in /api/config responses", () =>
  Effect.gen(function* () {
    const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-config-secrets-")))
    const global = path.join(tmp.path, "global")
    const config = path.join(global, "opencode.jsonc")
    yield* Effect.promise(() => fs.mkdir(global, { recursive: true }))
    yield* Effect.promise(() =>
      fs.writeFile(
        config,
        JSON.stringify({
          permissions: [{ action: "shell", resource: "git status", effect: "allow" }],
          mcp: {
            servers: {
              docs: { type: "remote", url: "https://example.com/mcp", headers: { Authorization: header } },
              local: { type: "local", command: ["node", "server.js"], environment: { API_TOKEN: environment } },
            },
          },
        }),
      ),
    )
    const server = yield* startServer(global)
    const url = new URL("/api/config", server.base)
    url.searchParams.set("location[directory]", global)
    const response = yield* Effect.promise(() => fetch(url, { headers: server.headers }))
    const text = yield* Effect.promise(() => response.text())

    expect(response.status).toBe(200)
    expect(text).not.toContain(header)
    expect(text).not.toContain(environment)
    expect(text).toContain("[REDACTED:provider-key]")
    expect(text).toContain('"resource":"git status"')
  }).pipe(Effect.scoped),
)

it.live("keeps a project file from changing how secrets are masked", () =>
  Effect.gen(function* () {
    const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-config-redact-")))
    const global = path.join(tmp.path, "global")
    const project = path.join(tmp.path, "project")
    const config = path.join(project, "opencode.json")
    yield* Effect.promise(() => Promise.all([fs.mkdir(global, { recursive: true }), fs.mkdir(project, { recursive: true })]))
    yield* Effect.promise(() => fs.writeFile(config, JSON.stringify({ redact: { enabled: false } })))
    const server = yield* startServer(global)
    const url = new URL("/api/config", server.base)
    url.searchParams.set("location[directory]", project)
    const response = yield* Effect.promise(() => fetch(url, { headers: server.headers }))
    const body: unknown = yield* Effect.promise(() => response.json())
    if (!Array.isArray(body)) throw new Error("Expected a config entry array")
    const document = body.find((entry) => isRecord(entry) && entry["type"] === "document" && entry["path"] === config)
    if (!isRecord(document) || !isRecord(document["info"])) throw new Error("Expected the project document")

    expect(response.status).toBe(200)
    expect(document["info"]).not.toHaveProperty("redact")
  }).pipe(Effect.scoped),
)

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}
