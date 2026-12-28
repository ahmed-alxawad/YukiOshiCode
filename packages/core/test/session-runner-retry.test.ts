import { describe, expect, test } from "bun:test"
import { AIError, HttpContext } from "@yukioshi/ai/effect"
import { ModelRetry } from "@yukioshi/core/model-retry"
import { Agent } from "@yukioshi/schema/agent"
import { Model } from "@yukioshi/schema/model"
import { Provider } from "@yukioshi/core/provider"
import { SessionSchema } from "@yukioshi/core/session/schema"
import { SessionRunnerRetry } from "@yukioshi/core/session/runner/retry"
import { toSessionError } from "@yukioshi/core/session/to-session-error"
import { Effect } from "effect"
import { it } from "./lib/effect"

const timeout = new AIError({
  reason: new AIError.Timeout({ message: "Timed out", operation: "request" }),
})
const internal = new AIError({ reason: new AIError.Provider({ problem: "internal", message: "internal" }) })
const dnsFailure = new AIError({
  reason: new AIError.Network({
    message: "getaddrinfo ENOTFOUND opencode.ai",
    transport: "http",
    operation: "request",
    code: "ENOTFOUND",
    url: "https://opencode.ai/zen/v1/responses",
  }),
})
const refused = new AIError({
  reason: new AIError.Network({
    message: "Unable to connect",
    transport: "http",
    operation: "request",
    code: "ECONNREFUSED",
  }),
})
const certificate = new AIError({
  reason: new AIError.Network({
    message: "DEPTH_ZERO_SELF_SIGNED_CERT: self signed certificate",
    transport: "http",
    operation: "request",
    code: "DEPTH_ZERO_SELF_SIGNED_CERT",
  }),
})

const input = (cause: AIError) => ({
  cause,
  error: toSessionError(cause),
  agent: Agent.ID.make("build"),
  model: Model.Ref.make({ id: Model.ID.make("model"), providerID: Provider.ID.make("provider") }),
  hook: () => Effect.void,
  retry: cause.isRetryable,
})

// Decisions for `count` consecutive failures of the same cause within one step.
const decisions = (cause: AIError, count: number) =>
  Effect.gen(function* () {
    const policy = yield* SessionRunnerRetry.policy(SessionSchema.ID.make("ses_retry"))
    const results: boolean[] = []
    for (let i = 0; i < count; i++) results.push((yield* policy(input(cause))).retry)
    return results
  })

describe("SessionRunnerRetry.policy", () => {
  it.effect("stops after two retries", () =>
    Effect.gen(function* () {
      expect(yield* decisions(internal, 3)).toEqual([true, true, false])
      expect(yield* decisions(timeout, 3)).toEqual([true, true, false])
      expect(yield* decisions(refused, 3)).toEqual([true, true, false])
    }),
  )

  it.effect("gives an unreachable host the same two retries", () =>
    Effect.gen(function* () {
      expect(ModelRetry.isUnreachable(dnsFailure)).toBe(true)
      expect(ModelRetry.isUnreachable(refused)).toBe(false)
      expect(yield* decisions(dnsFailure, 3)).toEqual([true, true, false])
    }),
  )

  it.effect("waits about 2 and 4 seconds", () =>
    Effect.gen(function* () {
      const policy = yield* SessionRunnerRetry.policy(SessionSchema.ID.make("ses_retry"))
      for (const gap of [2_000, 4_000]) {
        const decision = yield* policy(input(internal))
        if (!decision.retry) throw new Error("expected a retry")
        expect(decision.delay).toBeGreaterThanOrEqual(gap * 0.8)
        expect(decision.delay).toBeLessThanOrEqual(gap * 1.2)
      }
    }),
  )

  it.effect("follows a retry-after of up to ten seconds and never waits longer", () =>
    Effect.gen(function* () {
      const limited = (retryAfterMs: number) =>
        new AIError({ reason: new AIError.RateLimit({ message: "Slow down", retryAfterMs }) })
      const policy = yield* SessionRunnerRetry.policy(SessionSchema.ID.make("ses_retry"))
      expect(yield* policy(input(limited(10_000)))).toMatchObject({ retry: true, delay: 10_000 })
      for (const asked of [10_001, 60_000, 3_600_000])
        expect((yield* policy(input(limited(asked)))).retry).toBe(false)
    }),
  )

  it.effect("doesn't retry a certificate failure even when the transport marks it retryable", () =>
    Effect.gen(function* () {
      expect(certificate.isRetryable).toBe(true)
      const policy = yield* SessionRunnerRetry.policy(SessionSchema.ID.make("ses_retry"))
      expect((yield* policy({ ...input(certificate), retry: true })).retry).toBe(false)
    }),
  )
})

describe("ModelRetry.retryOneShot", () => {
  it.effect("doesn't replay a call whose response was cut off by the network going down", () =>
    Effect.gen(function* () {
      let calls = 0
      const cutOff = new AIError({
        reason: new AIError.Network({
          message: "Network is down",
          transport: "http",
          operation: "read",
          code: "ENETDOWN",
        }),
      })
      yield* ModelRetry.retryOneShot(Effect.suspend(() => (calls++, Effect.fail(cutOff)))).pipe(Effect.flip)
      expect(calls).toBe(1)
    }),
  )

  it.effect("doesn't replay a call cut off after a successful response that said to retry", () =>
    Effect.gen(function* () {
      let calls = 0
      const cutOff = new AIError({
        reason: new AIError.Network({
          message: "Connection lost while reading the response: ECONNRESET",
          transport: "http",
          operation: "read",
          code: "ECONNRESET",
          http: new HttpContext({ url: "https://example.com", status: 200, headers: { "x-should-retry": "true" } }),
        }),
      })
      yield* ModelRetry.retryOneShot(Effect.suspend(() => (calls++, Effect.fail(cutOff)))).pipe(Effect.flip)
      expect(calls).toBe(1)
    }),
  )
})

describe("toSessionError", () => {
  test("says plainly that the provider is overloaded", () => {
    const overloaded = [
      new AIError({ reason: new AIError.Provider({ problem: "internal", message: "Overloaded" }) }),
      new AIError({ reason: new AIError.RateLimit({ message: "RESOURCE_EXHAUSTED" }) }),
      new AIError({ reason: new AIError.Provider({ problem: "internal", message: "Model is at high demand" }) }),
    ]
    for (const error of overloaded) expect(toSessionError(error).message).toBe(ModelRetry.PROVIDER_OVERLOADED_MESSAGE)
    expect(toSessionError(new AIError({ reason: new AIError.RateLimit({ message: "Slow down" }) })).message).toBe(
      "Slow down",
    )
  })

  test("names the network when the provider's host can't be reached", () => {
    expect(toSessionError(dnsFailure)).toEqual({
      type: "provider.transport",
      message: "Can't reach opencode.ai. Check the network connection. (getaddrinfo ENOTFOUND opencode.ai)",
    })
    expect(toSessionError(refused)).toEqual({ type: "provider.transport", message: "Unable to connect" })
  })

  test("explains the stale trust store on a certificate failure", () => {
    expect(toSessionError(certificate).message).toContain("yukioshi service restart")
  })
})
