import { describe, expect, test } from "bun:test"
import { Redact } from "../src/redact"

// A key whose lines were masked one at a time (a BEGIN line on its own) leaves its body behind. These cases are
// the forms such a key takes in logs and error text: raw, indented by inspect, CRLF, and JSON-escaped.
const key = "-----BEGIN RSA PRIVATE KEY-----\nMIIFakeBody1\nFakeBody2\n-----END RSA PRIVATE KEY-----"
const body = /MIIFakeBody1|FakeBody2/

describe("key lines outside a complete block", () => {
  test.each([
    ["raw", key],
    ["indented", key.replaceAll("\n", "\n  ")],
    ["crlf", key.replaceAll("\n", "\r\n")],
    ["escaped", JSON.stringify(key).slice(1, -1)],
    ["twice escaped", JSON.stringify(JSON.stringify(key)).slice(1, -1)],
  ])("the whole %s key is masked", (_name, text) => {
    expect(Redact.mask(text)).not.toMatch(body)
  })

  test("a BEGIN line masked alone leaves no key body after its placeholder", () => {
    const cut = key.split("\n").map((line) => Redact.mask(line)).join("\n")
    const masked = Redact.mask(cut)
    expect(masked).not.toMatch(body)
    expect(masked).not.toContain("-----END")
  })

  test("key lines after a placeholder are masked, CRLF and escaped newlines included", () => {
    expect(Redact.mask("[REDACTED:private-key]\nMIIFakeBody1\nFakeBody2\n-----END RSA PRIVATE KEY-----")).not.toMatch(body)
    expect(Redact.mask("[REDACTED:private-key]\r\nMIIFakeBody1\r\nFakeBody2")).not.toMatch(body)
    expect(Redact.mask("[REDACTED:private-key]\\n  MIIFakeBody1\\n  FakeBody2")).not.toMatch(body)
  })

  test("key lines in front of a lone END line are masked", () => {
    const masked = Redact.mask("MIIFakeBody1\nFakeBody2\n-----END RSA PRIVATE KEY-----\nafter")
    expect(masked).not.toMatch(body)
    expect(masked).toContain("after")
  })
})

describe("normal text next to a placeholder stays readable", () => {
  test("a sentence after a placeholder is left alone", () => {
    const text = "[REDACTED:private-key]\nPlease retry the request later."
    expect(Redact.mask(text)).toBe(text)
  })

  test("a single word after a placeholder is left alone", () => {
    expect(Redact.mask("[REDACTED:private-key]\nRetrying")).toBe("[REDACTED:private-key]\nRetrying")
  })
})
