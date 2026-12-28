import { expect } from "bun:test"
import { mkdir, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { Session } from "@yukioshi/schema/session"
import { Effect, Schema } from "effect"
import { tmpdir } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { startServer } from "./fixture/server"

const SessionResponse = Schema.Struct({ data: Schema.toEncoded(Session.Info) })
const token = `ghp_${"a".repeat(36)}`

// A secret that only the user's own pattern knows
const own = "own-pattern-4711"

// A folder where the file should be: reading it fails on every system (Windows ignores mode bits).
async function makeUnreadable(file: string) {
  await rm(file)
  await mkdir(file)
}

const setup = Effect.fnUntraced(function* () {
  const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("opencode-session-export-")))
  const global = path.join(tmp.path, "global")
  const project = path.join(tmp.path, "project")
  yield* Effect.promise(async () => {
    await mkdir(global)
    await mkdir(project)
    await writeFile(path.join(global, "yukioshi.json"), JSON.stringify({ redact: { patterns: ["own-pattern-[0-9]+"] } }))
  })
  return { global, project }
})

const importSecret = Effect.fnUntraced(function* (global: string, project: string) {
  const server = yield* startServer(global)
  const request = (route: string, body?: unknown) =>
    Effect.promise(async () => {
      const url = new URL(route, server.base)
      url.searchParams.set("location[directory]", project)
      const response = await fetch(url, {
        method: body === undefined ? "GET" : "POST",
        headers: { ...server.headers, "content-type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
      })
      return { status: response.status, text: await response.text() }
    })
  const created = yield* request("/api/session", { location: { directory: project } })
  const template = Schema.decodeUnknownSync(SessionResponse)(JSON.parse(created.text))
  const id = Session.ID.create()
  const imported = yield* request("/api/experimental/session/import", {
    info: { ...template.data, id },
    location: { directory: project },
    messages: [
      {
        id: "msg_secret",
        type: "assistant",
        agent: "build",
        model: { providerID: "anthropic", id: "claude" },
        content: [{ type: "text", text: `the token is ${own}`, state: { signature: "text" } }],
        time: { created: 1, completed: 2 },
      },
    ],
  })
  expect(imported.status, imported.text).toBe(200)
  expect(JSON.parse(imported.text).data.location.directory).toBe(project)
  return { export: request(`/api/experimental/session/${id}/export`) }
})

it.live("masks the export of a session whose folder is gone with the global settings", () =>
  Effect.gen(function* () {
    const tmp = yield* setup()
    const session = yield* importSecret(tmp.global, tmp.project)
    yield* Effect.promise(() => rm(tmp.project, { recursive: true }))

    const exported = yield* session.export

    expect(exported.status, exported.text).toBe(200)
    expect(exported.text).not.toContain(own)
    expect(exported.text).toContain("[REDACTED:")
  }).pipe(Effect.scoped),
)

it.live("never exports unmasked when the settings file cannot be read", () =>
  Effect.gen(function* () {
    const tmp = yield* setup()
    yield* Effect.promise(() => makeUnreadable(path.join(tmp.global, "yukioshi.json")))
    const session = yield* importSecret(tmp.global, tmp.project)

    const exported = yield* session.export

    expect(exported.status, exported.text).toBe(500)
    expect(exported.text).not.toContain(own)
  }).pipe(Effect.scoped),
)

it.live("masks secrets in a session export that asks for the full transcript", () =>
  Effect.gen(function* () {
    const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("opencode-session-export-")))
    const server = yield* startServer(tmp.path)
    const request = (path: string, body?: unknown) =>
      Effect.promise(async () => {
        const url = new URL(path, server.base)
        url.searchParams.set("location[directory]", tmp.path)
        const response = await fetch(url, {
          method: body === undefined ? "GET" : "POST",
          headers: { ...server.headers, "content-type": "application/json" },
          body: body === undefined ? undefined : JSON.stringify(body),
        })
        const text = await response.text()
        expect(response.status, `${path}: ${text}`).toBe(200)
        return text
      })
    const template = Schema.decodeUnknownSync(SessionResponse)(JSON.parse(yield* request("/api/session", {})))
    const id = Session.ID.create()
    yield* request("/api/experimental/session/import", {
      info: { ...template.data, id },
      messages: [
        {
          id: "msg_secret",
          type: "assistant",
          agent: "build",
          model: { providerID: "anthropic", id: "claude" },
          content: [{ type: "text", text: `the token is ${token}`, state: { signature: "text" } }],
          time: { created: 1, completed: 2 },
        },
      ],
    })
    const exported = yield* request(`/api/experimental/session/${id}/export`)

    expect(exported).not.toContain(token)
    expect(exported).toContain("[REDACTED:")
  }).pipe(Effect.scoped),
)
