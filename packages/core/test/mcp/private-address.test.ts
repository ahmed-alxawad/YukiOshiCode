import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { testEffect } from "../lib/effect"
import { serve } from "./fixture/http"
import { remote, world } from "./harness"

const it = testEffect(Layer.empty)

describe("remote MCP private addresses", () => {
  it.live("refuses a loopback server before contacting it", () =>
    Effect.gen(function* () {
      const server = yield* serve({ era: "modern" })
      const place = yield* (yield* world).open({ refusePrivate: true, servers: { admin: remote(server.url) } })

      yield* place.settled("admin")

      expect(yield* place.status("admin")).toMatchObject({
        status: "failed",
        error: expect.stringContaining("not contacted"),
      })
      expect(server.seen.initializations).toBe(0)
    }),
  )
})
