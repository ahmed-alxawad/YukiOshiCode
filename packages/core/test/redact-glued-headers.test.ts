import { describe, expect, test } from "bun:test"
import { Redact } from "../src/redact"

const ANTHROPIC = "sk-ant-api03-Abc123Def456Ghi789Jkl012Mno345"

describe("redact keys glued to text with a hyphen", () => {
  test("an Anthropic key after a hyphen is masked", () => {
    const out = Redact.mask(`deploy-${ANTHROPIC} failed`)
    expect(out).not.toContain(ANTHROPIC)
    expect(out).toBe("deploy-[REDACTED:anthropic-key] failed")
  })

  test("other provider keys and env assignments glued with a hyphen are masked", () => {
    const glued = [
      "deploy-sk-proj-" + "A".repeat(40),
      "deploy-glpat-" + "a".repeat(20),
      "deploy-hf_" + "a".repeat(34),
      "deploy-npm_" + "a".repeat(36),
      "deploy-api_key=abcdefgh1234",
      "deploy-token=abcdefgh1234",
      "deploy-password=hunter22",
    ]
    for (const text of glued) expect(Redact.mask(text)).not.toContain(text.slice(text.indexOf("-") + 1, text.indexOf("-") + 12))
  })

  test("harmless text stays unchanged", () => {
    const harmless = [
      "deploy-task-42 finished",
      "commit 3f2a9c1d-release-notes merged",
      "src/redact-tokens.ts and src/mask-sk-helpers.ts",
      "slug: release-notes-for-v2-of-the-webhook-pipeline",
      "uuid 123e4567-e89b-12d3-a456-426614174000",
      "token-count: 4 tokens used",
      "risk-management-plan-2026-final",
    ]
    for (const text of harmless) expect(Redact.mask(text)).toBe(text)
  })

  test("header values are masked whatever the name, except content-type, accept and user-agent", () => {
    const out = Redact.maskDeep({
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
        "User-Agent": "yukioshi/1",
        Authorization: "Bearer abcdefgh12345678",
        "X-Signature-Id": "plain-looking-value",
        "X-Team": "platform",
      },
    })
    expect(out.headers["Content-Type"]).toBe("application/json")
    expect(out.headers.Accept).toBe("application/json")
    expect(out.headers["User-Agent"]).toBe("yukioshi/1")
    expect(out.headers.Authorization).not.toContain("abcdefgh")
    expect(out.headers["X-Signature-Id"]).not.toBe("plain-looking-value")
    expect(out.headers["X-Team"]).not.toBe("platform")
  })
})

describe("redaction speed on a 10 MB text", () => {
  test("finishes in bounded time without catastrophic backtracking", () => {
    const chunk = "deploy-sk-ant-api03-Abc123Def456Ghi789 task-42 a-b-c-d-e-f commit 3f2a9c1d src/x-y-z.ts "
    const text = chunk.repeat(Math.ceil((10 * 1024 * 1024) / chunk.length))
    const hostile = ("sk-ant-" + "-".repeat(64)).repeat(Math.ceil((10 * 1024 * 1024) / 71))
    for (const input of [text, hostile]) {
      const start = performance.now()
      Redact.mask(input)
      const ms = performance.now() - start
      console.log(`redact 10 MB: ${ms.toFixed(0)} ms`)
      expect(ms).toBeLessThan(20_000)
    }
  })
})
