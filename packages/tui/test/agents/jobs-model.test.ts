import { describe, expect, test } from "bun:test"
import { answerChoices, jobActions, jobOptions, sendModeFor } from "../../src/agents/jobs-model"
import { usageOptions } from "../../src/agents/dialog-usage"

const NOW = Date.UTC(2026, 11, 25, 12, 0)

describe("jobs dialog model", () => {
  test("a finished job can be read and opened, and nothing else", () => {
    expect(jobActions({ state: "done" }).map((item) => item.action)).toEqual(["read", "open"])
    expect(jobActions({ state: "failed" }).map((item) => item.action)).toEqual(["read", "open"])
  })

  test("a running job can take a message, be stopped, and be opened", () => {
    expect(jobActions({ state: "working" }).map((item) => item.action)).toEqual(["read", "send", "stop", "open"])
  })

  test("a job that waits for an answer offers the answer first of its kind", () => {
    expect(jobActions({ state: "waiting" }).map((item) => item.action)).toEqual([
      "read",
      "send",
      "answer",
      "stop",
      "open",
    ])
  })

  test("a message to a running turn is steered, any other is the next turn", () => {
    expect(sendModeFor("working")).toBe("steer")
    expect(sendModeFor("idle")).toBe("queue")
    expect(sendModeFor("held")).toBe("queue")
  })

  test("a permission request offers once, for the session, or deny", () => {
    const choices = answerChoices({ id: "r1", kind: "permission", title: "Run tests", options: [] } as any)
    expect(choices.map((choice) => choice.title)).toEqual(["Allow once", "Allow for this session", "Deny"])
    expect(choices[1]!.answer).toEqual({ decision: "allow", scope: "session", option: null, text: null })
    expect(choices[2]!.answer).toEqual({ decision: "deny", scope: "once", option: null, text: null })
  })

  test("a question offers its options and a free reply", () => {
    const choices = answerChoices({
      id: "q1",
      kind: "question",
      title: "Which file?",
      options: [{ id: "a", label: "a.ts" }],
    } as any)
    expect(choices.map((choice) => choice.title)).toEqual(["a.ts", "Type a reply"])
    expect(choices[0]!.answer).toEqual({ decision: "reply", scope: "once", option: "a", text: null })
    expect(choices[1]!.answer).toBe("text")
  })

  test("the list shows the title, the id and the state, with the reset time when held", () => {
    const options = jobOptions(
      [
        { id: "j1", agent: "claude", title: "Fix tests", state: "working" },
        { id: "j2", agent: "codex", title: undefined, state: "held", held_until: NOW + 90 * 60_000 },
      ] as any,
      NOW,
    )
    expect(options.map((option) => [option.title, option.description])).toEqual([
      ["Fix tests", "j1 · working"],
      ["Codex job", "j2 · held until the quota resets, resets in 1h 30m"],
    ])
  })
})

describe("usage dialog options", () => {
  test("one row per quota window, grouped by agent, and one row when there are no numbers", () => {
    const options = usageOptions(
      [
        {
          agent: "claude",
          fetched: NOW,
          source: "the status line",
          note: null,
          windows: [{ name: "5 hours", percent_left: 40, resets_at: NOW + 60 * 60_000, minutes: 300, model: null }],
        },
        { agent: "antigravity", fetched: NOW, source: "agy usage", note: null, windows: [] },
      ] as any,
      NOW,
    )
    expect(options.map((option) => [option.category, option.title])).toEqual([
      ["Claude Code", "5 hours: 40% left, resets in 1h 0m"],
      ["Antigravity", "No quota numbers reported"],
    ])
    expect(options[0]!.description).toBe("Claude Code: from the status line")
  })
})
