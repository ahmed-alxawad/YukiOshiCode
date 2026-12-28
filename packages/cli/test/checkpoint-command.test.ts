import { describe, expect, test } from "bun:test"
import { checkpointLine } from "../src/checkpoint/command"

describe("checkpointLine", () => {
  test("shows the short id, the UTC time, the file count and the first line of the prompt", () => {
    const line = checkpointLine({
      id: "0123456789abcdef0123",
      ref: "refs/yukioshi/checkpoints/ses_1",
      sessionID: "ses_1",
      time: 1767225600,
      message: "add the parser\n\nSession: ses_1\nTurn: 1",
      files: ["a.ts", "b.ts"],
    })
    expect(line).toBe("0123456789ab  2026-01-01 00:00  2 files  add the parser")
  })
})
