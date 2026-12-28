import { expect, test } from "bun:test"
import { Cause, Effect, Layer, Logger, Tracer } from "effect"
import { FetchHttpClient } from "effect/http"
import { OtlpExporter, OtlpSerialization } from "effect/observability"
import { Logging } from "../src/observability/logging.js"
import { Otlp } from "../src/observability/otlp.js"

test("exports a span through the configured OTLP trace endpoint", async () => {
  const requests: unknown[] = []
  const headers: string[] = []
  const paths: string[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      paths.push(new URL(request.url).pathname)
      headers.push(request.headers.get("x-otel-test") ?? "")
      requests.push(await request.json())
      return Response.json({})
    },
  })

  try {
    const tracing = Otlp.tracingLayer(
      { endpoint: server.url.origin, headers: "x-otel-test=present" },
      { client: "test", version: "1.0.0", channel: "local" },
    )
    const tracer = await Effect.service(Tracer.Tracer).pipe(
      Effect.withSpan("otlp-smoke"),
      Effect.provide(tracing),
      Effect.scoped,
      Effect.runPromise,
    )
    expect(tracer.context).toBeUndefined()

    expect(requests).toHaveLength(1)
    expect(paths).toEqual(["/v1/traces"])
    expect(headers).toEqual(["present"])
    expect(requests[0]).toMatchObject({
      resourceSpans: [
        {
          resource: {
            attributes: expect.arrayContaining([{ key: "service.name", value: { stringValue: "yukioshi" } }]),
          },
          scopeSpans: [{ spans: [expect.objectContaining({ name: "otlp-smoke" })] }],
        },
      ],
    })
  } finally {
    server.stop(true)
  }
})

test("the records sent to the OTLP endpoint are masked by the local line filter", () => {
  const sent: Array<{ message: unknown; cause: Cause.Cause<unknown> }> = []
  Logging.setLineFilter((line) => line.replaceAll("hunter2", "[REDACTED]"))
  try {
    const logger = Otlp.masked(
      Logger.make((options) => void sent.push({ message: options.message, cause: options.cause })),
    )
    logger.log({
      message: ["login failed with hunter2", { token: "hunter2", nested: ["hunter2"] }],
      logLevel: "Error",
      cause: Cause.fail(new Error("bad hunter2")),
      date: new Date(),
      fiber: {} as never,
    })
    expect(JSON.stringify(sent[0]?.message)).not.toContain("hunter2")
    expect(JSON.stringify(sent[0]?.message)).toContain("[REDACTED]")
    expect(Cause.pretty(sent[0]!.cause)).not.toContain("hunter2")
  } finally {
    Logging.setLineFilter((line) => line)
  }
})

test("annotations, span names and errors reach the OTLP endpoint masked", async () => {
  const bodies: string[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      bodies.push(await request.text())
      return Response.json({})
    },
  })
  Logging.setLineFilter((line) => line.replaceAll("hunter2", "[REDACTED]"))
  try {
    const layer = Logger.layer(
      Otlp.loggers({ endpoint: server.url.origin }, { client: "test", version: "1.0.0", channel: "local" }),
    ).pipe(
      Layer.provide(OtlpExporter.layerFlusher),
      Layer.provide(OtlpSerialization.layerJson),
      Layer.provide(FetchHttpClient.layer),
    )
    await Effect.logError("disk check", new Error("disk full at hunter2")).pipe(
      Effect.annotateLogs({ note: "uses hunter2", kept: "visible" }),
      Effect.withLogSpan("open hunter2"),
      Effect.provide(layer),
      Effect.scoped,
      Effect.runPromise,
    )
    const sent = bodies.join("")
    expect(sent).toContain("visible")
    expect(sent).toContain("uses [REDACTED]")
    expect(sent).toContain("open [REDACTED]")
    expect(sent).toContain("disk full at [REDACTED]")
    expect(sent).not.toContain("hunter2")
  } finally {
    Logging.setLineFilter((line) => line)
    server.stop(true)
  }
})
