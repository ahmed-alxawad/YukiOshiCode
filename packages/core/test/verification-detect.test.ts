import { describe, expect, it } from "bun:test"
import { detectTurnChangedFiles } from "../src/verification/runner.js"

// A client shaped like the 2.6.7 SDK: diff answers the file list, message.list answers { data }.
function fakeClient(options: { diffs: unknown[]; messages?: unknown[] }) {
  const calls: { diff: unknown[]; list: unknown[] } = { diff: [], list: [] }
  const client = {
    session: {
      diff: async (input: unknown) => {
        calls.diff.push(input)
        return options.diffs
      },
    },
    message: {
      list: async (input: unknown) => {
        calls.list.push(input)
        return { data: options.messages ?? [{ id: "msg_user_1", type: "user" }], cursor: {} }
      },
    },
  }
  return { client, calls }
}

describe("detectTurnChangedFiles with the 2.6.7 client", () => {
  it("reads the files of the newest user message's diff", async () => {
    const { client, calls } = fakeClient({ diffs: [{ file: "src/a.ts" }, { file: "src/b.ts" }] })
    const files = await detectTurnChangedFiles(client, "ses_1", undefined, process.cwd())
    expect(files.map((file) => file.path ?? file)).toEqual(["src/a.ts", "src/b.ts"])
    expect(calls.list[0]).toMatchObject({ sessionID: "ses_1", order: "desc" })
    expect(calls.diff[0]).toMatchObject({ sessionID: "ses_1", from: "msg_user_1", to: "msg_user_1" })
  })

  it("treats an empty diff as a turn that changed nothing, without a git status fallback", async () => {
    const { client } = fakeClient({ diffs: [] })
    const files = await detectTurnChangedFiles(client, "ses_1", undefined, "/nonexistent-dir-for-test")
    expect(files).toEqual([])
  })
})
