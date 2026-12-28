import { afterAll, describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { AIError, HttpContext } from "@yukioshi/ai/effect"
import { SessionFallback } from "@yukioshi/core/session/fallback"

const temporaryStates: string[] = []

afterAll(async () => {
  await Promise.all(temporaryStates.map((state) => fs.rm(state, { recursive: true, force: true })))
})

async function stateDirectory() {
  const state = await fs.mkdtemp(path.join(os.tmpdir(), "session-fallback-"))
  temporaryStates.push(state)
  return state
}

const http = (status: number, retry = "true") =>
  new HttpContext({ url: "https://provider.invalid/v1", status, headers: { "x-should-retry": retry } })

describe("SessionFallback", () => {
  test("switches models for provider-side failures", () => {
    expect(SessionFallback.eligible(new AIError({ reason: new AIError.Authentication({ message: "Bad key" }) }))).toBe(
      true,
    )
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.QuotaExceeded({ message: "Quota exhausted" }) }),
      ),
    ).toBe(true)
    expect(SessionFallback.eligible(new AIError({ reason: new AIError.RateLimit({ message: "Slow down" }) }))).toBe(
      true,
    )
    expect(
      SessionFallback.eligible(
        new AIError({
          reason: new AIError.Provider({ problem: "internal", message: "Service unavailable", http: http(503) }),
        }),
      ),
    ).toBe(true)
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.Timeout({ message: "Provider timed out", scope: "headers" }) }),
      ),
    ).toBe(true)
  })

  test("does not switch for content or request failures", () => {
    expect(SessionFallback.eligible(undefined)).toBe(false)
    expect(SessionFallback.eligible(new Error("user stopped the turn"))).toBe(false)
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.ContextOverflow({ message: "Prompt is too long" }) }),
      ),
    ).toBe(false)
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.ContentFilter({ message: "Blocked", http: http(400) }) }),
      ),
    ).toBe(false)
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.InvalidRequest({ message: "Invalid tool schema" }) }),
      ),
    ).toBe(false)
    // Authentication is an explicit fallback case even when the provider says not to retry this credential.
    expect(
      SessionFallback.eligible(
        new AIError({ reason: new AIError.Authentication({ message: "Unauthorized", http: http(401, "false") }) }),
      ),
    ).toBe(true)
  })

  test("lists untried model references in configured order", () => {
    const models = [" openai/gpt-5 ", "anthropic/claude-sonnet", "not-a-model", "google/gemini-pro"]
    expect(SessionFallback.candidates(models, new Set(["anthropic/claude-sonnet"]))).toEqual([
      "openai/gpt-5",
      "google/gemini-pro",
    ])
    expect(SessionFallback.candidates(undefined, new Set())).toEqual([])
  })

  test("routes around a resting model and follows short cooldown chains", async () => {
    const state = await stateDirectory()
    const now = 1_000_000
    expect(await SessionFallback.restingTarget("a/1", now, state)).toBeUndefined()

    await SessionFallback.rest("a/1", "b/2", 300, now, state)
    expect(await SessionFallback.restingTarget("a/1", now + 1000, state)).toBe("b/2")
    await SessionFallback.rest("b/2", "c/3", 300, now, state)
    expect(await SessionFallback.restingTarget("a/1", now + 1000, state)).toBe("c/3")
    expect(await SessionFallback.restingTarget("a/1", now + 301_000, state)).toBeUndefined()
  })

  test("does not rest at zero cooldown and terminates a loop of resting targets", async () => {
    const state = await stateDirectory()
    await SessionFallback.rest("a/1", "b/2", 0, 0, state)
    expect(await SessionFallback.restingTarget("a/1", 1, state)).toBeUndefined()
    await SessionFallback.rest("a/1", "b/2", 300, 0, state)
    await SessionFallback.rest("b/2", "a/1", 300, 0, state)
    expect(await SessionFallback.restingTarget("a/1", 1, state)).toBe("b/2")
  })

  test("serializes cooldown writes and treats corrupt state as empty", async () => {
    const state = await stateDirectory()
    await Promise.all([
      SessionFallback.rest("a/1", "b/2", 300, 0, state),
      SessionFallback.rest("c/3", "d/4", 300, 0, state),
    ])
    expect(await SessionFallback.restingTarget("a/1", 1, state)).toBe("b/2")
    expect(await SessionFallback.restingTarget("c/3", 1, state)).toBe("d/4")

    await fs.writeFile(path.join(state, "fallback-rest.json"), "invalid", "utf8")
    const reported: string[] = []
    expect(await SessionFallback.restingTarget("a/1", 1, state, (message) => reported.push(message))).toBeUndefined()
    expect(reported).toEqual([expect.stringContaining("not valid JSON")])
    await SessionFallback.rest("a/1", "b/2", 300, 0, state)
    expect(await SessionFallback.restingTarget("a/1", 1, state)).toBe("b/2")
  })
})
