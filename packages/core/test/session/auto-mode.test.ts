import { describe, expect, test } from "bun:test"
import { Duration, Effect } from "effect"
import type { SessionMessage } from "../../src/session/message.js"
import { SessionAutoMode } from "../../src/session/auto-mode.js"

const user = (id: string, text: string) => ({ id, type: "user", text, files: [], agents: [], skills: [] }) as unknown as SessionMessage.Info
const reply = (id: string, agent: string) => ({ id, type: "assistant", agent, content: [] }) as unknown as SessionMessage.Info
const switched = (id: string, agent: string) => ({ id, type: "agent-switched", agent }) as unknown as SessionMessage.Info

describe("auto mode plan", () => {
  test("asks the router for a new message that has no reply yet", () => {
    expect(SessionAutoMode.plan([user("u1", "fix the parser")])).toEqual({
      _tag: "ask",
      key: "u1",
      text: "fix the parser",
    })
  })

  test("a later step of the same turn keeps the mode of its first reply", () => {
    const messages = [user("u1", "fix the parser"), reply("a1", "build")]
    expect(SessionAutoMode.plan(messages)).toEqual({ _tag: "settled", mode: "build" })
  })

  test("a message with no text carries on in the last routed mode", () => {
    const messages = [user("u1", "research the options"), reply("a1", "research"), user("u2", "")]
    expect(SessionAutoMode.plan(messages)).toEqual({ _tag: "settled", mode: "research" })
  })

  test("a message with no text after switching to auto starts in build", () => {
    const messages = [user("u1", "research the options"), reply("a1", "research"), switched("s1", "auto"), user("u2", "")]
    expect(SessionAutoMode.plan(messages)).toEqual({ _tag: "settled", mode: "build" })
  })

  test("the router reads at most MAX_TEXT_LENGTH characters", () => {
    const long = "a".repeat(SessionAutoMode.MAX_TEXT_LENGTH + 50)
    const decided = SessionAutoMode.plan([user("u1", long)])
    expect(decided._tag === "ask" && decided.text.length).toBe(SessionAutoMode.MAX_TEXT_LENGTH)
  })
})

describe("auto mode choose", () => {
  test("a mode named in the text is used without calling the router", async () => {
    let calls = 0
    const mode = await Effect.runPromise(
      SessionAutoMode.choose({
        text: "use research mode: what are the options",
        ask: () => Effect.sync(() => ((calls += 1), "build")),
      }),
    )
    expect(mode).toBe("research")
    expect(calls).toBe(0)
  })

  test("the router's answer is used", async () => {
    const mode = await Effect.runPromise(
      SessionAutoMode.choose({ text: "make the thing work", ask: () => Effect.succeed("goal") }),
    )
    expect(mode).toBe("goal")
  })

  test("a router failure falls back to the keyword guess", async () => {
    const mode = await Effect.runPromise(
      SessionAutoMode.choose({ text: "why does this crash", ask: () => Effect.fail("boom") }),
    )
    expect(mode).toBe("reasoning")
  })

  test("a router that is too slow falls back to the keyword guess", async () => {
    const mode = await Effect.runPromise(
      SessionAutoMode.choose({
        text: "explain the cache",
        ask: () => Effect.never,
        timeout: Duration.millis(20),
      }),
    )
    expect(mode).toBe("reasoning")
  })

  test("an interrupt is not swallowed by the fallback", async () => {
    const exit = await Effect.runPromiseExit(
      SessionAutoMode.choose({ text: "x", ask: () => Effect.interrupt }),
    )
    expect(exit._tag).toBe("Failure")
  })
})
