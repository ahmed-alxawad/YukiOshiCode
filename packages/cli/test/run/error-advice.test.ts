import { describe, expect, test } from "bun:test"
import { explainRunFailure } from "../../src/run/error-advice"

describe("run failure advice", () => {
  test("a rejected key points at yukioshi providers login", () => {
    const text = explainRunFailure({ type: "provider.auth", message: "Unauthorized" })
    expect(text.startsWith("Unauthorized\n")).toBe(true)
    expect(text).toContain("yukioshi providers login")
  })

  test("a rate limit offers another model and fallback.models", () => {
    const text = explainRunFailure({ type: "provider.rate-limit", message: "Too many requests" })
    expect(text).toContain("--model provider/model")
    expect(text).toContain("fallback.models")
  })

  test("a timeout names the setting and the fallback, not a generic transport hint", () => {
    const failure = {
      type: "provider.transport",
      message: "Provider response headers timed out (raise the provider's headerTimeout setting to wait longer)",
    }
    const text = explainRunFailure(failure)
    expect(text).toContain("headerTimeout")
    expect(text).toContain("fallback.models")
    expect(text).not.toContain("internet connection")
  })

  test("an unreachable provider says what to check", () => {
    expect(explainRunFailure({ type: "provider.transport", message: "fetch failed" })).toContain("VPN or proxy")
  })

  test("a failure with no advice passes through unchanged", () => {
    expect(explainRunFailure({ type: "unknown", message: "boom" })).toBe("boom")
  })

  test("503, 404, 400 and an empty response each get their next step", () => {
    const advise = (status: number | undefined, message = "failed", type = "unknown") =>
      explainRunFailure({ type, message, status })
    expect(advise(503)).toContain("HTTP 503")
    expect(advise(404)).toContain("yukioshi models")
    expect(advise(400, "API key not valid", "provider.invalid-request")).toContain("yukioshi providers login")
    expect(advise(400, "max_tokens is too large", "provider.invalid-request")).toBe("max_tokens is too large")
    expect(advise(undefined, "empty response with no content")).toContain("could not be used")
  })

  test("a key the provider echoes back is removed", () => {
    const key = "AIzaSyA-abcdefghijklmnopqrstuvwxyz01234"
    const text = explainRunFailure({ type: "unknown", message: `GET https://example.test/v1?key=${key} failed` })
    expect(text).not.toContain(key)
  })
})
