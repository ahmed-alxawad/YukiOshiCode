import { describe, expect, test } from "bun:test"
import { agentChoices, agentCompletionOpen, agentOptions, agentQuery } from "../../src/agents/complete"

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

  test("the agent words name the --docker flag the user can type", () => {
    const claude = agentOptions().find((option) => option.display.includes("claude"))
    expect(claude?.description).toContain("--docker")
    for (const word of ["codex", "agy", "opencode"]) {
      const option = agentOptions().find((item) => item.display.includes(word))
      expect(option?.description).toContain("--docker")
    }
  })

  test("the popup choices are the words that start with the typed text", () => {
    expect(agentChoices("").length).toBe(agentOptions().length)
    expect(agentChoices("cl").map((option) => option.display)).toEqual(["%claude"])
    expect(agentChoices("u").map((option) => option.display)).toEqual(["%usage"])
    expect(agentChoices("x")).toEqual([])
  })
})
