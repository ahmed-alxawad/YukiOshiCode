import fs from "node:fs/promises"
import path from "node:path"
import { expect } from "bun:test"
import { ApiUsageReport } from "@yukioshi/core/api-usage-report"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Effect, Layer } from "effect"
import { tmpdir } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { ServerFetch } from "../src/fetch"

const bucket = { rows: 0, input: 0, output: 0, cacheRead: 0, cost: null, costSource: "unknown" as const }
const period = { ...bucket, models: [] }
const empty = { today: period, week: period, month: period, skipped: { subscription: 0, unknown: 0 } }

/** Requests the API spend of a location from a server whose ApiUsageReport answers with `get`. */
const request = (get: ApiUsageReport.Interface["get"]) =>
  Effect.gen(function* () {
    const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-usage-api-endpoint-")))
    const global = path.join(tmp.path, "global")
    yield* Effect.promise(() => fs.mkdir(global))
    const handler = yield* ServerFetch.make(
      {
        database: { path: ":memory:" },
        config: { directory: global },
        fs: { filewatcher: false },
        models: { fetch: false },
      },
      {
        overrides: [
          ApiUsageReport.node.replace(
            makeLocationNode({
              service: ApiUsageReport.Service,
              layer: Layer.succeed(ApiUsageReport.Service, ApiUsageReport.Service.of({ get })),
              deps: [],
            }),
          ),
        ],
      },
    )
    const url = new URL("/api/experimental/usage/api", "http://yukioshi.local")
    url.searchParams.set("location[directory]", tmp.path)
    const response = yield* Effect.promise(() => handler(new Request(url)))
    return { status: response.status, body: yield* Effect.promise(() => response.json()) }
  })

it.live("returns the API spend of today, the week and the month, with the rows left out", () =>
  Effect.gen(function* () {
    const summary = {
      ...empty,
      today: { ...period, rows: 2, input: 1200, output: 80, cacheRead: 0, cost: 0.84, costSource: "estimate" as const },
      week: { ...period, rows: 3, cost: 1.1, costSource: "provider" as const },
      month: { ...period, rows: 3, cost: 1.1, costSource: "provider" as const },
      skipped: { subscription: 4, unknown: 1 },
    }
    const result = yield* request(() => Effect.succeed(summary))

    expect(result.status).toBe(200)
    expect(result.body).toMatchObject({ data: summary })
  }),
)

it.live("reports an unknown price as null, never as zero", () =>
  Effect.gen(function* () {
    const result = yield* request(() => Effect.succeed(empty))

    expect(result.status).toBe(200)
    expect(result.body).toMatchObject({ data: { today: { cost: null, costSource: "unknown" } } })
  }),
)
