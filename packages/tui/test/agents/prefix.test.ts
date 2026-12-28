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

  test("accepts the antigravity word as well as agy", () => {
    expect(parseAgentPrompt("%antigravity check the build")).toEqual(parseAgentPrompt("%agy check the build"))
    expect(parseAgentPrompt("%antigravity --new check")).toEqual({
      kind: "task",
      agent: "antigravity",
      task: "check",
      session: "fresh",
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
    expect(parseAgentPrompt("%jobs and more")).toMatchObject({ kind: "invalid" })
  })

  test("the prefix must be at the start, but spaces before an agent word or %jobs do not change it", () => {
    expect(parseAgentPrompt("fix %claude")).toBeUndefined()
    expect(parseAgentPrompt("50% of the time")).toBeUndefined()
    expect(parseAgentPrompt("  %claude fix")).toEqual(parseAgentPrompt("%claude fix"))
    expect(parseAgentPrompt("   %claude")).toEqual({ kind: "task", agent: "claude", task: "" })
    expect(parseAgentPrompt("  %agy --session abc-1 check")).toEqual(parseAgentPrompt("%agy --session abc-1 check"))
    expect(parseAgentPrompt("  %codex --pick")).toEqual({ kind: "pick", agent: "codex" })
    expect(parseAgentPrompt("  %jobs")).toEqual({ kind: "jobs" })
    expect(parseAgentPrompt("  %jobs and more")).toEqual(parseAgentPrompt("%jobs and more"))
  })

  test("spaces before the other commands stay ordinary text", () => {
    expect(parseAgentPrompt("  %usage")).toBeUndefined()
    expect(parseAgentPrompt("  %plan refactor")).toBeUndefined()
    expect(parseAgentPrompt("  %open job_12")).toBeUndefined()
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

  test("--docker asks for a container, only as the user's own flag before the session flags", () => {
    expect(parseAgentPrompt("%claude --docker fix it")).toEqual({ kind: "task", agent: "claude", task: "fix it", isolation: "docker" })
    expect(parseAgentPrompt("%codex --docker --new fix it")).toEqual({
      kind: "task",
      agent: "codex",
      task: "fix it",
      session: "fresh",
      isolation: "docker",
    })
    expect(parseAgentPrompt("%claude --docker")).toEqual({ kind: "task", agent: "claude", task: "", isolation: "docker" })
    // Without the flag, or with the word only inside the text, the job keeps the sandbox: no isolation is read.
    expect((parseAgentPrompt("%claude fix it") as { isolation?: string }).isolation).toBeUndefined()
    expect((parseAgentPrompt("%claude fix --docker") as { isolation?: string }).isolation).toBeUndefined()
    expect(parseAgentPrompt("%claude --dockerx fix")).toEqual({ kind: "task", agent: "claude", task: "--dockerx fix" })
  })

  test("--docker with a list, or without a task of its own form, is refused and keeps the text", () => {
    expect(parseAgentPrompt("%claude --docker --pick")).toMatchObject({ kind: "invalid" })
    expect(parseAgentPrompt("%claude --docker --pick")).not.toMatchObject({ isolation: "docker" })
  })

  test("continues the folder's session by default and starts fresh with --new", () => {
    expect(parseAgentPrompt("%claude fix it")).toEqual({ kind: "task", agent: "claude", task: "fix it" })
    expect(parseAgentPrompt("%codex --new fix it")).toEqual({
      kind: "task",
      agent: "codex",
      task: "fix it",
      session: "fresh",
    })
    expect(parseAgentPrompt("%opencode --new")).toEqual({ kind: "task", agent: "opencode", task: "", session: "fresh" })
  })

  test("continues a named session with --session and lists the sessions with --pick", () => {
    expect(parseAgentPrompt("%agy --session abc-1 check")).toEqual({
      kind: "task",
      agent: "antigravity",
      task: "check",
      session: { pick: "abc-1" },
    })
    expect(parseAgentPrompt("%claude --pick")).toEqual({ kind: "pick", agent: "claude" })
  })

  test("leaves a flag that is not complete as ordinary text", () => {
    expect(parseAgentPrompt("%claude --pick now")).toEqual({
      kind: "invalid",
      message: '"%claude --pick" takes no text. Send "%claude --pick" alone to list the sessions, or "%claude --session <id> <text>" to continue one.',
    })
    expect(parseAgentPrompt("%codex --session")).toEqual({ kind: "task", agent: "codex", task: "--session" })
    expect(parseAgentPrompt("%claude --newer idea")).toEqual({ kind: "task", agent: "claude", task: "--newer idea" })
  })
})

describe("the session forks of a prompt", () => {
  test("--session <id> --fork starts a new session from it, --take takes it over", () => {
    expect(parseAgentPrompt("%claude --session s-1 --fork check")).toEqual({
      kind: "task",
      agent: "claude",
      task: "check",
      session: { fork: "s-1" },
    })
    expect(parseAgentPrompt("%codex --session s-2 --take")).toEqual({
      kind: "task",
      agent: "codex",
      task: "",
      session: { take: "s-2" },
    })
  })
})

describe("@name messages", () => {
  test("reads @name followed by text as a message to a job", () => {
    expect(parseAgentPrompt("@claude fix the test")).toEqual({ kind: "message", target: "claude", text: "fix the test" })
  })

  test("a bare @name or a file mention is not a message, so it stays ordinary text", () => {
    expect(parseAgentPrompt("@src/app.tsx")).toBeUndefined()
    expect(parseAgentPrompt("@claude ")).toBeUndefined()
    expect(parseAgentPrompt(" @claude fix")).toBeUndefined()
  })
})
