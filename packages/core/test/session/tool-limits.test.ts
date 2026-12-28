import { describe, expect, test } from "bun:test"
import type { Tool } from "@yukioshi/schema/tool"
import type { SessionMessage } from "../../src/session/message"
import { ToolLimits } from "../../src/session/tool-limits"

type Call = readonly [tool: string, input: unknown, content: ReadonlyArray<Tool.Content>]

const text = (value: string): Tool.Content => ({ type: "text", text: value })
const user = () => ({ type: "user" }) as unknown as SessionMessage.Info
const assistant = (...calls: ReadonlyArray<Call>) =>
  ({
    type: "assistant",
    content: calls.map(([name, input, content]) => ({
      type: "tool",
      id: "call",
      name,
      state: { status: "completed", input, content },
    })),
  }) as unknown as SessionMessage.Info

describe("ToolLimits", () => {
  test("counts earlier calls in this turn with the same tool, input, and content", () => {
    const input = { filePath: "a.ts", limit: 10 }
    const output = [text("text")]
    const messages = [
      assistant(["read", { filePath: "a.ts" }, [text("old")]]),
      user(),
      assistant(["read", input, output]),
      assistant(["read", { limit: 10, filePath: "a.ts" }, ToolLimits.withNudge(output, "read", 3)]),
      assistant(["read", input, [text("changed")]], ["grep", input, output]),
    ]

    expect(ToolLimits.priorRepeats(messages, "read", input, output)).toBe(2)
    expect(ToolLimits.priorRepeats(messages, "read", input, [text("new")])).toBe(0)
  })

  test("nudges from the third identical call, more firmly from the fifth", () => {
    expect(ToolLimits.nudge("read", 2)).toBe("")
    expect(ToolLimits.nudge("read", 3)).toContain("3rd time this turn")
    expect(ToolLimits.nudge("read", 5)).toContain("Stop repeating this call")
    expect(ToolLimits.nudge("read", 22)).toContain("22 times")
    expect(ToolLimits.stripNudge(`result${ToolLimits.nudge("read", 4)}`)).toBe("result")
  })

  test("resolves per-tool time limits and keeps tools with their own waiting policy", () => {
    expect(ToolLimits.timeoutFor(undefined, "read")).toBeUndefined()
    expect(ToolLimits.timeoutFor({ timeout: 60_000 }, "webfetch")).toBe(60_000)
    expect(ToolLimits.timeoutFor({ timeout: 60_000 }, "shell")).toBeUndefined()
    expect(ToolLimits.timeoutFor({ timeout: 60_000 }, "subagent")).toBeUndefined()
    expect(ToolLimits.timeoutFor({ timeout: 60_000 }, "question")).toBeUndefined()

    const limits = { timeout: { "*": 120_000, webfetch: 30_000, subagent: 600_000, grep: 0 } }
    expect(ToolLimits.timeoutFor(limits, "webfetch")).toBe(30_000)
    expect(ToolLimits.timeoutFor(limits, "read")).toBe(120_000)
    expect(ToolLimits.timeoutFor(limits, "question")).toBeUndefined()
    expect(ToolLimits.timeoutFor(limits, "subagent")).toBe(600_000)
    expect(ToolLimits.timeoutFor(limits, "grep")).toBeUndefined()
    expect(ToolLimits.timeoutMessage("webfetch", 30_000)).toContain("within 30 s")
  })
})
