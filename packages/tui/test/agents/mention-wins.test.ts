import { describe, expect, test } from "bun:test"
import { startsWithMention } from "../../src/agents/prefix"
import { resolve } from "../../src/config"

describe("a picked mention wins over a job name", () => {
  test("a file or agent named like a job stays a mention", () => {
    expect(startsWithMention("@claude fix it", ["@claude"])).toBe(true)
    expect(startsWithMention("@claude notes.md fix it", ["@claude notes.md"])).toBe(true)
  })
  test("typed text, or a mention later in the prompt, does not count", () => {
    expect(startsWithMention("@claude look at @src/a.ts", ["@src/a.ts"])).toBe(false)
    expect(startsWithMention("@claude fix it", [undefined])).toBe(false)
  })
})

describe("the stop-all key and the user's own keys", () => {
  const keys = (keybinds: Record<string, string>) =>
    resolve({ keybinds }, { terminalSuspend: true }).keybinds.get("agent.jobs.stop_all")

  test("is bound by default", () => {
    expect(keys({}).length).toBe(1)
  })
  test("gives way when the user uses the key for something else", () => {
    expect(keys({ "session.first": "home,ctrl+alt+x" }).length).toBe(0)
  })
  test("stays when the user sets it", () => {
    expect(keys({ "session.first": "ctrl+alt+x", "agent.jobs.stop_all": "ctrl+alt+x" }).length).toBe(1)
  })
})
