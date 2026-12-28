import { Cause, Context, Effect, type Fiber, Layer, Logger, References, Tracer } from "effect"
import { FetchHttpClient } from "effect/http"
import { OtlpExporter, OtlpLogger, OtlpSerialization, OtlpTracer } from "effect/observability"
import { maskText } from "./logging.js"
import { runID } from "./shared.js"

export interface Options {
  readonly endpoint?: string
  readonly headers?: string
}

export interface App {
  readonly client: string
  readonly version: string
  readonly channel: string
}

function parseHeaders(value?: string) {
  return value
    ? value.split(",").reduce(
        (acc, entry) => {
          const [key, ...value] = entry.split("=")
          acc[key] = value.join("=")
          return acc
        },
        {} as Record<string, string>,
      )
    : undefined
}

function resourceAttributes() {
  const value = process.env.OTEL_RESOURCE_ATTRIBUTES
  if (!value) return {}
  try {
    return Object.fromEntries(
      value.split(",").map((entry) => {
        const index = entry.indexOf("=")
        if (index < 1) throw new Error("Invalid OTEL_RESOURCE_ATTRIBUTES entry")
        return [decodeURIComponent(entry.slice(0, index)), decodeURIComponent(entry.slice(index + 1))]
      }),
    )
  } catch {
    return {}
  }
}

export function resource(app: App = { client: "yukioshi", version: "unknown", channel: "local" }): {
  serviceName: string
  serviceVersion: string
  attributes: Record<string, string>
} {
  return {
    serviceName: "yukioshi",
    serviceVersion: app.version,
    attributes: {
      ...resourceAttributes(),
      "deployment.environment.name": app.channel,
      "yukioshi.client": app.client,
      "yukioshi.run": runID(),
      "service.instance.id": runID(),
    },
  }
}

// The local log is masked line by line; the records sent to the endpoint are masked the same way, so a secret in a
// message, a cause or an annotation leaves the machine masked.
function maskValue(value: unknown): unknown {
  if (typeof value === "string") return maskText(value)
  // An Error keeps its text: its message is not an enumerable field, so walking its fields would leave only {}.
  if (value instanceof Error) return maskText(value.stack ?? `${value.name}: ${value.message}`)
  if (value instanceof Date) return value
  if (Array.isArray(value)) return value.map(maskValue)
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, maskValue(item)]))
  }
  return value
}

// The exporter reads annotations and span names from the fiber, not from the record.
function maskedFiber(fiber: Fiber.Fiber<unknown, unknown>): Fiber.Fiber<unknown, unknown> {
  const getRef = <A>(ref: Context.Reference<A>): A => {
    const value: unknown = fiber.getRef(ref)
    if (ref.key === References.CurrentLogAnnotations.key) return maskValue(value) as A
    if (ref.key === References.CurrentLogSpans.key) return maskValue(value) as A
    return value as A
  }
  return Object.create(fiber, { getRef: { value: getRef } })
}

export function masked(logger: Logger.Logger<unknown, void>) {
  return Logger.make<unknown, void>((options) =>
    logger.log({
      ...options,
      message: maskValue(options.message),
      fiber: maskedFiber(options.fiber),
      cause: options.cause.reasons.length === 0 ? options.cause : Cause.fail(maskText(Cause.pretty(options.cause))),
    }),
  )
}

export function loggers(options: Options | undefined, app: App) {
  if (!options?.endpoint) return []
  return [
    OtlpLogger.make({
      url: `${options.endpoint}/v1/logs`,
      resource: resource(app),
      headers: parseHeaders(options.headers),
    }).pipe(Effect.map(masked)),
  ]
}

export function tracingLayer(options: Options | undefined, app: App) {
  if (!options?.endpoint) return Layer.empty
  return Layer.effect(
    Tracer.Tracer,
    OtlpTracer.make({
      url: `${options.endpoint}/v1/traces`,
      resource: resource(app),
      headers: parseHeaders(options.headers),
    }),
  ).pipe(
    Layer.provide(OtlpSerialization.layerJson),
    Layer.provide(FetchHttpClient.layer),
    Layer.provide(OtlpExporter.layerFlusher),
  )
}

export * as Otlp from "./otlp.js"
