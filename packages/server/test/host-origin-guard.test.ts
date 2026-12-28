import { expect } from "bun:test"
import { Effect } from "effect"
import { it } from "../../core/test/lib/effect"
import { ServerFetch } from "../src/fetch"

const options = {
  app: { version: "test-version" },
  database: { path: ":memory:" },
  config: { project: false },
  models: { fetch: false },
  fs: { filewatcher: false },
} as const

it.live("rejects unexpected hosts on passwordless loopback routes", () =>
  Effect.gen(function* () {
    const handler = yield* ServerFetch.make({ ...options, hostname: "127.0.0.1" })
    const request = (host: string) =>
      Effect.promise(() =>
        handler(
          new Request("http://localhost/api/credential/cred_missing/activate", {
            method: "POST",
            headers: { host },
          }),
        ),
      )

    expect((yield* request("attacker.example")).status).toBe(403)
    expect((yield* request("localhost:3000")).status).toBe(204)
  }),
)

it.live("rejects cross-origin unsafe methods even without Fetch Metadata", () =>
  Effect.gen(function* () {
    const handler = yield* ServerFetch.make(options)
    const request = (headers: Record<string, string>) =>
      Effect.promise(() =>
        handler(
          new Request("http://localhost:3000/api/credential/cred_missing/activate", {
            method: "POST",
            headers,
          }),
        ),
      )

    expect((yield* request({ origin: "https://attacker.example", host: "localhost:3000" })).status).toBe(403)
    expect((yield* request({ origin: "http://localhost:3000", host: "localhost:3000" })).status).toBe(204)
    expect((yield* request({ host: "localhost:3000" })).status).toBe(204)
  }),
)

it.live("leaves the Host check to the password when the server has one", () =>
  Effect.gen(function* () {
    const handler = yield* ServerFetch.make({ ...options, hostname: "127.0.0.1", password: "server-secret" })
    const response = yield* Effect.promise(() =>
      handler(new Request("http://localhost/api/credential/cred_missing/activate", {
        method: "POST",
        headers: { host: "attacker.example" },
      })),
    )
    expect(response.status).toBe(401)
  }),
)

it.live("does not restrict the Host header when the server listens beyond loopback", () =>
  Effect.gen(function* () {
    const handler = yield* ServerFetch.make({ ...options, hostname: "0.0.0.0" })
    const response = yield* Effect.promise(() =>
      handler(new Request("http://localhost/api/credential/cred_missing/activate", {
        method: "POST",
        headers: { host: "reachable.example" },
      })),
    )
    expect(response.status).not.toBe(403)
  }),
)
