export * as ModelRetry from "./model-retry.js"

import { AIError } from "@yukioshi/ai/effect"
import { Clock, Duration, Effect, Pull, Schedule } from "effect"

interface Input {
  readonly cause: AIError
  readonly retry: boolean
}

// A turn stays bounded: two retries, at most 10 seconds apart. A provider that asks for a longer wait, or an outage
// that outlasts both retries, is shown at once, so the user (or a fallback model) can take another model.
const RETRY_MAX = 2
const RETRY_DELAY_MAX = 10_000

export const PROVIDER_OVERLOADED_MESSAGE = "Provider is overloaded. Try another model or provider if this continues."

const OVERLOADED =
  /overloaded|service unavailable|service_unavailable|service-unavailable|resource exhausted|resource_exhausted|high demand|spikes? in demand|(?:currently|temporarily) at capacity/i

/** Whether the failure says the provider has more requests than it can serve. */
export const isOverloaded = (reason: AIError["reason"]) =>
  (reason._tag === "RateLimit" || reason._tag === "Provider") && OVERLOADED.test(`${reason.message} ${reason.body ?? ""}`)

const retryAfter = (input: Input) => {
  if (input.cause.reason._tag === "RateLimit" || input.cause.reason._tag === "Provider")
    return input.cause.reason.retryAfterMs
  return undefined
}

// 2s, then 4s, never more than the longest delay. A `retry-after` within that bound raises the gap to what was asked.
const schedule = Schedule.max([Schedule.exponential("2 seconds"), Schedule.recurs(RETRY_MAX)]).pipe(
  Schedule.jittered,
  Schedule.setInputType<Input>(),
  Schedule.modifyDelay(({ input, duration }) =>
    Effect.succeed(
      Duration.millis(Math.min(RETRY_DELAY_MAX, Math.ceil(Math.max(Duration.toMillis(duration), retryAfter(input) ?? 0)))),
    ),
  ),
)

// This machine has no network path to the provider: the host name didn't resolve, or there is no route or interface.
const UNREACHABLE_CODES = new Set(["ENOTFOUND", "EAI_AGAIN", "ENETUNREACH", "EHOSTUNREACH", "ENETDOWN"])

/** Whether the failure says this machine has no network path to the provider's host. */
export const isUnreachable = (error: AIError) =>
  error.reason._tag === "Network" && error.reason.code !== undefined && UNREACHABLE_CODES.has(error.reason.code)

// A certificate failure is permanent until the trust store changes, so another attempt cannot fix it.
const CERTIFICATE_FAILURE =
  /(?:ERR_CERT_|ERR_TLS_CERT_|DEPTH_ZERO_SELF_SIGNED_CERT|SELF_SIGNED_CERT_IN_CHAIN|UNABLE_TO_VERIFY_LEAF_SIGNATURE|UNABLE_TO_GET_ISSUER_CERT|CERT_HAS_EXPIRED|CERT_NOT_YET_VALID|CERT_SIGNATURE_FAILURE|CERT_REVOKED|HOSTNAME_MISMATCH|UNKNOWN_CA|certificate verify failed|self[ -]signed certificate)/i

/** Whether the failure is certificate validation that another attempt cannot fix. */
export const isCertificateFailure = (reason: AIError["reason"]) =>
  reason._tag === "Network" && CERTIFICATE_FAILURE.test(`${reason.code ?? ""} ${reason.message}`)

export const policy = Effect.gen(function* () {
  const step = yield* Schedule.toStep(schedule)
  let attempt = 1
  return (input: Input) =>
    Effect.gen(function* () {
      if (isCertificateFailure(input.cause.reason)) return undefined
      const now = yield* Clock.currentTimeMillis
      const next = yield* step(now, input).pipe(Pull.catchDone(() => Effect.succeed(undefined)))
      if (!next) return undefined
      const [, duration] = next
      attempt++
      // Waiting longer than the bound would look like a hang, so a provider that asks for it is not retried.
      const asked = retryAfter(input) ?? 0
      return { attempt, delay: Math.ceil(Duration.toMillis(duration)), retry: input.retry && asked <= RETRY_DELAY_MAX }
    })
})

/** Retry a buffered model call from scratch; failed attempts never contribute to its returned output. */
export const retry = <A, R>(effect: Effect.Effect<A, AIError, R>) =>
  Effect.gen(function* () {
    const decide = yield* policy
    while (true) {
      const result = yield* Effect.result(effect)
      if (result._tag === "Success") return result.success
      const decision = yield* decide({ cause: result.failure, retry: result.failure.isRetryable })
      if (!decision?.retry) return yield* result.failure
      yield* Effect.sleep(Duration.millis(decision.delay))
    }
  })

// One-shot generations (stateless text, images, decisions) can be billed per attempt, so they retry only failures
// the provider never ran, with the same limit, backoff and retry-after handling.
// Only codes that fail before a connection exists: a dropped interface or route can also fail a response already being read.
const NOT_SENT_CODES = new Set(["ECONNREFUSED", "ENOTFOUND", "EAI_AGAIN"])

const notRun = (error: AIError) => {
  if (error.reason._tag === "ContentFilter") return false
  if (error.reason.http !== undefined && error.reason.http.status >= 400) {
    const hint = error.reason.http.headers["x-should-retry"]
    if (hint === "true" || hint === "false") return hint === "true"
  }
  const reason = error.reason
  if (reason._tag === "RateLimit") return true
  if (reason._tag === "Provider") return reason.http?.status === 503 || reason.http?.status === 529
  if (reason._tag === "Network")
    return reason.delivery === "not-sent" || (reason.code !== undefined && NOT_SENT_CODES.has(reason.code))
  return false
}

/** Retry a one-shot call only when the provider clearly didn't run it: rate limits, overload, unreachable hosts. */
export const retryOneShot = <A, R>(effect: Effect.Effect<A, AIError, R>) =>
  Effect.gen(function* () {
    const decide = yield* policy
    while (true) {
      const result = yield* Effect.result(effect)
      if (result._tag === "Success") return result.success
      const decision = yield* decide({ cause: result.failure, retry: notRun(result.failure) })
      if (!decision?.retry) return yield* result.failure
      yield* Effect.sleep(Duration.millis(decision.delay))
    }
  })
