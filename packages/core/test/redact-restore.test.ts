import { describe, expect, test } from "bun:test"
import { Redact } from "../src/redact"

const FIRST = "ghp_123456789012345678901234567890123456"
const SECOND = "ghp_abcdefghijklmnopqrstuvwxyz0123456789"

describe("masked config sections", () => {
  test("a deleted plugin does not hand its secret to the plugin that moves into its place", () => {
    const stored = [
      ["alpha", { apiKey: FIRST }],
      ["beta", { apiKey: SECOND }],
    ]
    const sent = Redact.maskSecretSection(stored).slice(1)
    expect(Redact.restoreSecretSection(stored, sent)).toEqual([["beta", { apiKey: SECOND }]])
  })

  test("a masked value with no stored secret to match is refused, and the message names the entry", () => {
    const sent = Redact.maskSecretSection([["new", { apiKey: FIRST }]])
    expect(() => Redact.restoreSecretSection([], sent)).toThrow(Redact.SecretRestoreError)
    expect(() => Redact.restoreSecretSection([], sent)).toThrow("new")
  })
})

describe("edits that name a shared placeholder", () => {
  test("an edit that uses a placeholder for two different secrets is refused", () => {
    const content = `first=${FIRST}\nsecond=${SECOND}\n`
    expect(() => Redact.resolveEdit(content, "[REDACTED:github-token]", "changed", undefined)).toThrow(
      "several different secrets",
    )
  })

  test("an edit that names no shared placeholder still resolves", () => {
    const content = `first=${FIRST}\nsecond=${SECOND}\n`
    expect(Redact.resolveEdit(content, "plain text", "other text", undefined)).toEqual({
      oldString: "plain text",
      newString: "other text",
    })
  })
})
