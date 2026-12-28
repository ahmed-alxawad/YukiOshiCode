import { loadedRules } from "../../src/util/session"
import { describe, expect, test } from "bun:test"
import { contextAdvice, contextParts, contextSummary } from "../../src/util/session"
import { Locale } from "../../src/util/locale"

describe("util.session contextSummary", () => {
  test("says nothing is used yet when the session has no usage", () => {
    expect(contextSummary(undefined)).toBe("No context used yet. It fills up as you send messages.")
  })

  test("names the tokens, the limit and the percent", () => {
    expect(contextSummary({ tokens: 12345, percent: 6, limit: 200000 })).toBe(
      `Context: ${Locale.number(12345)} tokens of ${Locale.number(200000)} (6%).`,
    )
  })

  test("leaves out the limit when the model does not report one", () => {
    expect(contextSummary({ tokens: 900 })).toBe(`Context: ${Locale.number(900)} tokens.`)
  })

  test("adds the compaction hint only near the limit", () => {
    const hint = " Near the limit: automatic compaction shortens older messages if it is on. /compact shortens them now."
    expect(contextSummary({ tokens: 80, percent: 79, limit: 100 })).not.toContain("Near the limit")
    expect(contextSummary({ tokens: 80, percent: 80, limit: 100 })).toBe(
      `Context: ${Locale.number(80)} tokens of ${Locale.number(100)} (80%).${hint}`,
    )
  })
})

test("lists the rule files that were given to the model, once each", () => {
  const synthetic = (paths: string[]) => ({ type: "synthetic", metadata: { instruction: { paths } } })
  expect(
    loadedRules([
      synthetic(["/p/AGENTS.md", "/p/.yukioshi/rules/ts.md"]),
      synthetic(["/p/.yukioshi/rules/ts.md"]),
      { type: "user" },
    ]),
  ).toEqual(["/p/.yukioshi/rules/ts.md"])
})

describe("util.session contextParts and contextAdvice", () => {
  const user = { type: "user", id: "u1", text: "x".repeat(400) }
  const reply = {
    type: "assistant",
    id: "a1",
    content: [
      { type: "text", text: "y".repeat(200) },
      { type: "tool", id: "t1", name: "read", state: { status: "completed", input: { path: "a.ts" }, content: [{ type: "text", text: "z".repeat(4000) }] } },
    ],
  }

  test("splits the session text into estimated tokens by kind", () => {
    const parts = contextParts([user, reply] as any)
    expect(parts.yours).toBe(100)
    expect(parts.replies).toBe(50)
    expect(parts.tools).toBeGreaterThan(1000)
  })

  test("suggests /compact or a new session once half full", () => {
    const parts = contextParts([user] as any)
    expect(contextAdvice({ percent: 60 }, parts).join("\n")).toContain("/compact")
    expect(contextAdvice({ percent: 60 }, parts).join("\n")).toContain("/new")
    expect(contextAdvice({ percent: 10 }, parts).join("\n")).not.toContain("/new")
  })

  test("tells the user to ask for less output when tool results fill most of it", () => {
    const parts = contextParts([user, reply] as any)
    expect(contextAdvice({ percent: 10 }, parts).join("\n")).toContain("Most of it is tool output")
  })

  test("says nothing without usage", () => {
    expect(contextAdvice(undefined, contextParts([user] as any))).toEqual([])
  })
})
