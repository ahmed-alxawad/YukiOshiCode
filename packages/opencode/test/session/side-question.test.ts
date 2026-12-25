import { describe, expect, test } from "bun:test"
import { cleanAnswer, cleanQuestion, sideQuestionText } from "../../src/session/side-question"

describe("side question", () => {
  test("an empty or blank question is refused", () => {
    expect(cleanQuestion("")).toBeUndefined()
    expect(cleanQuestion("  \n\t ")).toBeUndefined()
  })

  test("the question is trimmed before it is sent", () => {
    expect(cleanQuestion("  what does this file do?  \n")).toBe("what does this file do?")
  })

  test("an empty answer counts as no answer", () => {
    expect(cleanAnswer("")).toBeUndefined()
    expect(cleanAnswer(" \n ")).toBeUndefined()
  })

  test("the answer is trimmed", () => {
    expect(cleanAnswer("\nIt is the config loader.\n")).toBe("It is the config loader.")
  })

  test("the prompt carries the conversation and the question", () => {
    const text = sideQuestionText({ conversation: "user: fix the build", question: "which file is it?" })
    expect(text).toContain("user: fix the build")
    expect(text).toContain("which file is it?")
  })

  test("a session with no messages still gives a valid prompt", () => {
    const text = sideQuestionText({ conversation: "", question: "what can you do?" })
    expect(text).toContain("(no messages yet)")
    expect(text).toContain("what can you do?")
  })
})
