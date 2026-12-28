import { describe, expect, test } from "bun:test"
import { Message, ToolCallPart, ToolResultPart } from "@yukioshi/ai/effect"
import { RedactSession } from "@yukioshi/core/redact-session"
import { toSessionError } from "@yukioshi/core/session/to-session-error"

const ghp = "ghp_123456789012345678901234567890123456"
const other = "ghp_abcdefghijklmnopqrstuvwxyzabcdefghij"

describe("RedactSession", () => {
  test("masks user text, tool input and tool results of a request", () => {
    const sent = JSON.stringify(
      RedactSession.maskMessages(
        [
          Message.user(`my token is ${ghp}`),
          Message.assistant([ToolCallPart.make({ id: "c1", name: "shell", input: { command: `echo ${ghp}` } })]),
          Message.tool(ToolResultPart.make({ id: "c1", name: "shell", result: { type: "text", value: ghp } })),
          Message.tool(
            ToolResultPart.make({
              id: "c2",
              name: "read",
              result: { type: "content", value: [{ type: "text", text: ghp }] },
            }),
          ),
        ],
        undefined,
      ),
    )
    expect(sent).not.toContain(ghp)
    expect(sent).toContain("[REDACTED:github-token]")
  })

  test("sends everything when redact is off, and keeps an allowed value", () => {
    const messages = [Message.user(`token ${ghp}`)]
    expect(JSON.stringify(RedactSession.maskMessages(messages, { enabled: false }))).toContain(ghp)
    expect(JSON.stringify(RedactSession.maskMessages(messages, { allow: [ghp] }))).toContain(ghp)
  })

  test("applies the user's own patterns", () => {
    expect(
      JSON.stringify(RedactSession.maskMessages([Message.user("id CUST-4711")], { patterns: ["CUST-\\d+"] })),
    ).not.toContain("CUST-4711")
  })

  test("masks tool content and metadata, and leaves output and file data alone", () => {
    const file = { type: "file", uri: "data:image/png;base64,aGVsbG8=", mime: "image/png" }
    const result = { content: [{ type: "text", text: ghp }, file], output: ghp, metadata: { diff: ghp } }
    RedactSession.maskResult(result, undefined)
    expect(JSON.stringify([result.content, result.metadata])).not.toContain(ghp)
    expect(result.content[1]).toEqual(file)
    expect(result.output).toBe(ghp)
  })

  test("masks content that is derived from the output", () => {
    const result: { content?: unknown; output: unknown } = { output: { value: ghp } }
    RedactSession.maskResult(result, undefined)
    expect(JSON.stringify(result.content)).not.toContain(ghp)
  })

  test("puts the file's secret back into an edit", () => {
    expect(
      RedactSession.restoreEdit(`key: ${ghp}\n`, "key: [REDACTED:github-token]", "k: [REDACTED:github-token]", undefined),
    ).toEqual({ oldString: `key: ${ghp}`, newString: `k: ${ghp}` })
  })

  test("refuses a placeholder that cannot be traced back", () => {
    expect(() =>
      RedactSession.restoreEdit(`a ${ghp}\nb ${other}\n`, "", "a [REDACTED:github-token]", undefined),
    ).toThrow("several different secrets")
    expect(() => RedactSession.restoreEdit(`a ${ghp}\n`, "", "b [REDACTED:provider-key]", undefined)).toThrow(
      "cannot be matched",
    )
  })

  test("keeps a placeholder that is ordinary text", () => {
    expect(RedactSession.restoreEdit("plain\n", "", "[REDACTED:token]", undefined).newString).toBe("[REDACTED:token]")
  })

  test("masks the response body of a provider error", () => {
    expect(JSON.stringify(toSessionError(new Error(`bad ${ghp}`)))).not.toContain(ghp)
  })
})
