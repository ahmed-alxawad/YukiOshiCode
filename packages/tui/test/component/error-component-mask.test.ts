import { describe, expect, test } from "bun:test"
import { buildIssueURL, crashText } from "../../src/component/error-component"

describe("crash screen masking", () => {
  test("masks provider keys in the message and stack before they are shown or put in the issue link", () => {
    const key = `sk-proj-${"a".repeat(40)}`
    const message = `request failed with key ${key}`
    const stack = `Error: request failed with key ${key}\n    at run (/app/run.ts:1:1)`
    const url = buildIssueURL(crashText(message), crashText(stack), "0.0.0")
    expect(crashText(message)).not.toContain(key)
    expect(crashText(stack)).not.toContain(key)
    expect(url.toString()).not.toContain(key)
    expect(url.toString()).not.toContain(encodeURIComponent(key))
  })
})
