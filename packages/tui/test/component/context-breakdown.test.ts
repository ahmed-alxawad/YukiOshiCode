import { describe, expect, test } from "bun:test"
import { contextBreakdown, type ContextMessage } from "../../src/component/context-breakdown"

function assistant(id: string, tokens: { input: number; output: number }): ContextMessage {
  return {
    info: {
      id,
      role: "assistant",
      tokens: { input: tokens.input, output: tokens.output, reasoning: 0, cache: { read: 0, write: 0 } },
    } as never,
    parts: [],
  }
}

function user(id: string, text: string): ContextMessage {
  return {
    info: { id, role: "user" } as never,
    parts: [{ id: `${id}-text`, type: "text", text } as never],
  }
}

function readTool(id: string, output: string): ContextMessage["parts"][number] {
  return {
    id,
    type: "tool",
    tool: "read",
    state: { status: "completed", input: { filePath: "a.ts" }, output, title: "a.ts", metadata: {}, time: {} },
  } as never
}

function bashTool(id: string, output: string): ContextMessage["parts"][number] {
  return {
    id,
    type: "tool",
    tool: "bash",
    state: { status: "completed", input: { command: "ls" }, output, title: "ls", metadata: {}, time: {} },
  } as never
}

describe("contextBreakdown", () => {
  test("is empty before any answer has been counted", () => {
    const result = contextBreakdown([user("u1", "hello")], 200_000)
    expect(result.used).toBe(0)
    expect(result.advice).toEqual(["Nothing is in the context yet."])
  })

  test("uses the real token count of the last answer as the total", () => {
    const result = contextBreakdown([user("u1", "hi"), assistant("a1", { input: 900, output: 100 })], 10_000)
    expect(result.used).toBe(1000)
    expect(result.limit).toBe(10_000)
  })

  test("splits the estimated parts into conversation, files and tools, with the rest as system", () => {
    const messages: ContextMessage[] = [
      user("u1", "x".repeat(400)),
      {
        info: { id: "a1", role: "assistant", tokens: { input: 5000, output: 100, reasoning: 0, cache: { read: 0, write: 0 } } } as never,
        parts: [readTool("p1", "y".repeat(4000)), bashTool("p2", "z".repeat(800))],
      },
    ]
    const result = contextBreakdown(messages, 200_000)
    expect(result.conversation).toBe(100)
    expect(result.files).toBeGreaterThanOrEqual(1000)
    expect(result.tools).toBeGreaterThanOrEqual(200)
    expect(result.system).toBe(result.used - result.conversation - result.files - result.tools)
    expect(result.system).toBeGreaterThanOrEqual(0)
  })

  test("never shows a negative system share when the estimate is larger than the real count", () => {
    const messages: ContextMessage[] = [
      user("u1", "x".repeat(40_000)),
      assistant("a1", { input: 100, output: 10 }),
    ]
    expect(contextBreakdown(messages, 200_000).system).toBe(0)
  })

  test("advises reading less when files fill a large part of the context", () => {
    const messages: ContextMessage[] = [
      user("u1", "look"),
      {
        info: { id: "a1", role: "assistant", tokens: { input: 4000, output: 100, reasoning: 0, cache: { read: 0, write: 0 } } } as never,
        parts: [readTool("p1", "y".repeat(12_000))],
      },
    ]
    const result = contextBreakdown(messages, 200_000)
    expect(result.advice.some((line) => /lines you need/.test(line))).toBe(true)
  })

  test("advises a new session when the context is close to its limit", () => {
    const result = contextBreakdown([assistant("a1", { input: 9000, output: 500 })], 10_000)
    expect(result.advice.some((line) => /\/new/.test(line))).toBe(true)
  })

  test("says there is room when nothing is large", () => {
    const result = contextBreakdown([user("u1", "hi"), assistant("a1", { input: 2000, output: 100 })], 200_000)
    expect(result.advice).toEqual(["Plenty of room. Nothing to trim."])
  })
})
