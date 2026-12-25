import { describe, expect, test } from "bun:test"
import { agentCompletionOpen, agentOptions, agentQuery } from "../../src/agents/complete"

describe("agent completion", () => {
  test("reads the word typed after a leading percent sign", () => {
    expect(agentQuery("%")).toBe("")
    expect(agentQuery("%cl")).toBe("cl")
    expect(agentQuery("%cl ")).toBeUndefined()
    expect(agentQuery("fix %cl")).toBeUndefined()
    expect(agentQuery("%c1")).toBeUndefined()
  })

  test("opens on a percent sign and on the start of a known word only", () => {
    expect(agentCompletionOpen("%")).toBe(true)
    expect(agentCompletionOpen("%c")).toBe(true)
    expect(agentCompletionOpen("%us")).toBe(true)
    expect(agentCompletionOpen("%usage")).toBe(false)
    expect(agentCompletionOpen("%cx")).toBe(false)
    expect(agentCompletionOpen("%foo")).toBe(false)
    expect(agentCompletionOpen("%claude fix")).toBe(false)
    expect(agentCompletionOpen("hello")).toBe(false)
  })

  test("lists every word with its prefix and a description", () => {
    const options = agentOptions()
    expect(options.map((option) => option.display)).toEqual([
      "%claude",
      "%codex",
      "%agy",
      "%opencode",
      "%auto",
      "%plan",
      "%usage",
      "%jobs",
      "%open",
    ])
    for (const option of options) expect(option.description.length).toBeGreaterThan(0)
  })
})
