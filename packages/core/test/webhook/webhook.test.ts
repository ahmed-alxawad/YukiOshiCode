import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Location } from "@yukioshi/core/location"
import { Webhook } from "@yukioshi/core/webhook/index"
import { WebhookPlugin } from "@yukioshi/core/webhook/plugin"
import { Form } from "@yukioshi/schema/form"
import { Permission } from "@yukioshi/schema/permission"
import { SessionEvent } from "@yukioshi/schema/session-event"
import { Global } from "@yukioshi/util/global"
import { Effect, Ref, Stream } from "effect"
import { it } from "../lib/effect"
import { host } from "../plugin/host"

const hook = { url: "https://hooks.example.com/yukioshi", secret: "s3cret" }

describe("webhook helpers", () => {
  test("signs the exact body with HMAC-SHA256 under the secret", () => {
    const body = JSON.stringify({ event: "turn.finished" })
    expect(Webhook.signature(body, "s3cret")).toMatch(/^sha256=[0-9a-f]{64}$/)
    expect(Webhook.signature(body, "s3cret")).toBe(Webhook.signature(body, "s3cret"))
    expect(Webhook.signature(body, "other")).not.toBe(Webhook.signature(body, "s3cret"))
  })

  test("sends every event unless the hook names some", () => {
    expect(Webhook.wants(hook as never, "turn.failed")).toBe(true)
    expect(Webhook.wants({ ...hook, events: ["turn.finished"] } as never, "turn.failed")).toBe(false)
  })

  test("shortens long text before it is sent", () => {
    expect(Webhook.text("x".repeat(400)).length).toBeLessThanOrEqual(301)
  })
})

describe("webhook delivery", () => {
  it.effect("retries a server error twice and then gives up", () =>
    Effect.gen(function* () {
      const calls = yield* Ref.make(0)
      const fetcher = (async () => {
        await Effect.runPromise(Ref.update(calls, (n) => n + 1))
        return new Response("boom", { status: 500 })
      }) as unknown as typeof fetch
      const payload = {
        event: "turn.finished" as const,
        time: "t",
        session: { id: "s", title: "t" },
        project: { directory: "/p" },
      }
      const result = yield* Effect.promise(() =>
        Webhook.deliver(hook as never, payload, { fetch: fetcher, timeoutMs: 1000 }).then(
          () => "ok",
          () => "failed",
        ),
      )
      expect(result).toBe("failed")
      expect(yield* Ref.get(calls)).toBe(3)
    }),
  )

  it.effect("does not follow a redirect to another host, so the signature stays home", () =>
    Effect.gen(function* () {
      const seen = yield* Ref.make<string[]>([])
      const fetcher = (async (url: string) => {
        await Effect.runPromise(Ref.update(seen, (items) => [...items, String(url)]))
        return new Response(null, { status: 302, headers: { location: "https://elsewhere.example.net/x" } })
      }) as unknown as typeof fetch
      const payload = {
        event: "turn.finished" as const,
        time: "t",
        session: { id: "s", title: "t" },
        project: { directory: "/p" },
      }
      const result = yield* Effect.promise(() =>
        Webhook.deliver(hook as never, payload, { fetch: fetcher, timeoutMs: 1000 }).then(
          () => "ok",
          () => "failed",
        ),
      )
      expect(result).toBe("failed")
      expect(yield* Ref.get(seen)).toEqual([hook.url])
    }),
  )
})

describe("webhook plugin", () => {
  it.effect("posts a finished turn to the global webhook and never to an untrusted project's", () =>
    Effect.gen(function* () {
      const base = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-webhook-")))
      const globalDir = path.join(base, "config")
      const project = path.join(base, "project")
      yield* Effect.promise(() => Promise.all([mkdir(globalDir), mkdir(project)]))
      const received = yield* Ref.make<Array<{ path: string; body: string }>>([])
      const server = Bun.serve({
        port: 0,
        hostname: "127.0.0.1",
        fetch: async (request) => {
          const entry = { path: new URL(request.url).pathname, body: await request.text() }
          await Effect.runPromise(Ref.update(received, (items) => [...items, entry]))
          return new Response("ok")
        },
      })
      const listeners: Array<(event: unknown) => Effect.Effect<void>> = []
      const bus = {
        listen: (fn: never) =>
          Effect.sync(() => {
            listeners.push(fn)
            return Effect.void
          }),
      }
      const entries = [
        {
          type: "document",
          path: path.join(globalDir, "yukioshi.json"),
          info: { webhooks: [{ url: `http://127.0.0.1:${server.port}/hook` }] },
        },
        {
          type: "document",
          path: path.join(project, "yukioshi.json"),
          info: { webhooks: [{ url: `http://127.0.0.1:${server.port}/project` }] },
        },
      ]
      const location = new Location.Info({
        directory: project as never,
        project: { id: "global" as never, directory: project as never, canonical: project as never },
      })
      // ses_1 runs in this project, ses_other somewhere else: its turns are another Location's to report.
      const session = {
        get: (input: { sessionID: string }) =>
          Effect.succeed({ location: { directory: input.sessionID === "ses_1" ? project : base } } as never),
      }
      yield* WebhookPlugin.Plugin.effect(host({ location, session })).pipe(
        Effect.provideService(Bus.Service, bus as never),
        Effect.provideService(Config.Service, {
          entries: () => Effect.succeed(entries as never),
          changes: () => Stream.empty,
        } as never),
        Effect.provideService(Global.Service, Global.make({ config: globalDir, state: path.join(base, "state") })),
      )
      const emit = (type: string, data: unknown) =>
        Effect.forEach(listeners, (listener) => listener({ type, location: { directory: project }, data }), {
          discard: true,
        })
      // Execution events are published without a location.
      yield* Effect.forEach(listeners, (listener) =>
        Effect.forEach(["ses_1", "ses_other"], (sessionID) =>
          listener({ type: SessionEvent.Execution.Succeeded.type, data: { sessionID } }),
        ),
      )
      yield* emit(Permission.Event.Asked.type, { sessionID: "ses_1", action: "shell", resources: ["ls"] })
      yield* emit(Form.Event.Created.type, { form: { sessionID: "ses_1", fields: [{}] } })
      // Delivery is not awaited by the plugin, so give the local server a moment to receive.
      yield* Effect.promise(() => new Promise((done) => setTimeout(done, 500)))
      const sent = yield* Ref.get(received)
      server.stop(true)
      expect(sent.filter((item) => item.path === "/project")).toEqual([])
      expect(sent.map((item) => (JSON.parse(item.body) as { event: string }).event).sort()).toEqual([
        "permission.asked",
        "question.asked",
        "turn.finished",
      ])
      yield* Effect.promise(() => rm(base, { recursive: true, force: true }))
    }),
  )
})
