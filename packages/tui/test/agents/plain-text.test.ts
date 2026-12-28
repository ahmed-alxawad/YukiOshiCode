import { describe, expect, test } from "bun:test"
import { formatPlan, formatUsageSource, formatWindow, plainNotice } from "../../src/agents/format"
import { answerChoices, jobOptions } from "../../src/agents/jobs-model"
import { formatFocusView } from "../../src/routes/session/focus"

// Text from the backend, an agent or a session can carry escape sequences that would reach the terminal.
const BAD = "a\u001b[2J\u0007b\u009dc"
const clean = (text: string) => !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/.test(text)

describe("text shown by the agent screens has no control characters", () => {
  test("usage and plan", () => {
    expect(clean(formatWindow({ name: BAD, model: BAD, percent_left: 5, resets_at: null } as never, 0))).toBe(true)
    expect(clean(formatUsageSource({ agent: "claude", source: BAD, note: BAD, windows: [] } as never))).toBe(true)
    const plan = { agent: "claude", model: BAD, effort: BAD, reason: BAD, others: [{ agent: "codex", percent_left: null, why_not: BAD }] }
    expect(clean(formatPlan(plan as never))).toBe(true)
  })

  test("job titles, reply labels, notices and the focus view", () => {
    const rows = jobOptions([{ id: "j1", agent: "claude", state: "idle", title: BAD } as never], 0)
    expect(clean(rows[0]!.title)).toBe(true)
    const choices = answerChoices({ kind: "question", options: [{ id: "o", label: BAD }] } as never)
    expect(clean(choices[0]!.title)).toBe(true)
    const notice = plainNotice({ title: BAD, message: BAD })
    expect(clean(notice.title + notice.message)).toBe(true)
    expect(clean(formatFocusView({ prompt: BAD, answer: BAD, tools: [{ name: BAD, count: 1 }] }))).toBe(true)
  })
})
