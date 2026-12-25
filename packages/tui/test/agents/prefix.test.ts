import { describe, expect, test } from "bun:test"
import { parseAgentPrompt } from "../../src/agents/prefix"

describe("agent prefix", () => {
  test("sends a task to each named agent", () => {
    expect(parseAgentPrompt("%claude fix the test")).toEqual({ kind: "task", agent: "claude", task: "fix the test" })
    expect(parseAgentPrompt("%codex review")).toEqual({ kind: "task", agent: "codex", task: "review" })
    expect(parseAgentPrompt("%opencode add a log line")).toEqual({
      kind: "task",
      agent: "opencode",
      task: "add a log line",
    })
    expect(parseAgentPrompt("%auto write docs")).toEqual({ kind: "task", agent: "auto", task: "write docs" })
  })

  test("maps the agy word to the antigravity agent", () => {
    expect(parseAgentPrompt("%agy check the build")).toEqual({
      kind: "task",
      agent: "antigravity",
      task: "check the build",
    })
  })

  test("keeps a multi-line task, and a newline may separate the word from the task", () => {
    expect(parseAgentPrompt("%claude\nfirst line\nsecond line")).toEqual({
      kind: "task",
      agent: "claude",
      task: "first line\nsecond line",
    })
  })

  test("an agent word without a task keeps an empty task for the caller to refuse", () => {
    expect(parseAgentPrompt("%claude")).toEqual({ kind: "task", agent: "claude", task: "" })
    expect(parseAgentPrompt("%claude   ")).toEqual({ kind: "task", agent: "claude", task: "" })
  })

  test("reads the commands", () => {
    expect(parseAgentPrompt("%usage")).toEqual({ kind: "usage" })
    expect(parseAgentPrompt("%usage ")).toEqual({ kind: "usage" })
    expect(parseAgentPrompt("%jobs")).toEqual({ kind: "jobs" })
    expect(parseAgentPrompt("%plan")).toEqual({ kind: "plan", task: "" })
    expect(parseAgentPrompt("%plan refactor the parser")).toEqual({ kind: "plan", task: "refactor the parser" })
    expect(parseAgentPrompt("%open")).toEqual({ kind: "open", target: "" })
    expect(parseAgentPrompt("%open job_12")).toEqual({ kind: "open", target: "job_12" })
    expect(parseAgentPrompt("%open job_12 now")).toBeUndefined()
  })

  test("a bare command with extra text stays ordinary text", () => {
    expect(parseAgentPrompt("%usage is high today")).toBeUndefined()
    expect(parseAgentPrompt("%jobs and more")).toBeUndefined()
  })

  test("the prefix must be at the very start", () => {
    expect(parseAgentPrompt(" %claude fix")).toBeUndefined()
    expect(parseAgentPrompt("fix %claude")).toBeUndefined()
    expect(parseAgentPrompt("50% of the time")).toBeUndefined()
  })

  test("an unknown or partial word stays ordinary text", () => {
    expect(parseAgentPrompt("%")).toBeUndefined()
    expect(parseAgentPrompt("%foo do it")).toBeUndefined()
    expect(parseAgentPrompt("%claudex fix")).toBeUndefined()
    expect(parseAgentPrompt("%Claude fix")).toBeUndefined()
    expect(parseAgentPrompt("%claude,fix")).toBeUndefined()
  })

  test("text without the prefix is not an agent prompt", () => {
    expect(parseAgentPrompt("")).toBeUndefined()
    expect(parseAgentPrompt("!ls")).toBeUndefined()
    expect(parseAgentPrompt("/usage")).toBeUndefined()
  })
})
