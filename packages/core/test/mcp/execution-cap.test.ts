import { describe, expect, test } from "bun:test"
import { DEFAULT_EXECUTION_TIMEOUT } from "@yukioshi/core/mcp/client"
import { Effect, Layer } from "effect"
import { testEffect } from "../lib/effect"
import { serve } from "./fixture/http"
import { remote, world } from "./harness"

const it = testEffect(Layer.empty)
const encoder = new TextEncoder()

// A tool call that reports progress every 20 ms and never answers.
const progressing = (token: unknown) => {
  let timer: ReturnType<typeof setInterval> | undefined
  return new Response(
    new ReadableStream({
      start(controller) {
        timer = setInterval(() => {
          const note = { jsonrpc: "2.0", method: "notifications/progress", params: { progressToken: token, progress: 1 } }
          controller.enqueue(encoder.encode(`data: ${JSON.stringify(note)}\n\n`))
        }, 20)
      },
      cancel() {
        clearInterval(timer)
      },
    }),
    { headers: { "content-type": "text/event-stream" } },
  )
}

describe("MCP execution limit", () => {
  test("the default limit is 30 minutes, not 12 hours", () => {
    expect(DEFAULT_EXECUTION_TIMEOUT).toBe(30 * 60 * 1_000)
  })

  it.live("a call that keeps reporting progress still ends at the limit", () =>
    Effect.gen(function* () {
      const server = yield* serve({ era: "modern" })
      server.intercept((_, body) => {
        if (body?.method !== "tools/call") return undefined
        const meta = (body.params as { _meta?: { progressToken?: unknown } } | undefined)?._meta
        return progressing(meta?.progressToken)
      })
      // A short limit from the user's own config, so the test does not wait for the default one.
      const place = yield* (yield* world).open({
        servers: { fixture: remote(server.url, { pool: false, timeout: { execution: 300 } }) },
      })
      yield* place.settled("fixture")
      const started = Date.now()
      const result = yield* place.mcp.callTool({ server: "fixture", name: "echo" }).pipe(Effect.result)
      expect(result._tag).toBe("Failure")
      expect(Date.now() - started).toBeLessThan(10_000)
    }),
  )
})
