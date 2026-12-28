import { describe, expect, test } from "bun:test"
import { Effect, Exit } from "effect"
import type { SessionMessage } from "../../src/session/message"
import { SessionStep } from "../../src/session/runner/step"
import { ToolLimits } from "../../src/session/tool-limits"
import { Tool } from "../../src/tool"

const text = (value: string) => ({ type: "text", text: value }) as const
const call = { name: "read", input: { filePath: "a.ts" } }
const completed = (content: ReadonlyArray<Tool.Content>) =>
  ({
    type: "assistant",
    content: [{ type: "tool", id: "call", name: "read", state: { status: "completed", input: call.input, content } }],
  }) as unknown as SessionMessage.Info

describe("SessionStep.limitTool", () => {
  test("fails a call that runs past its time limit with the limit message", async () => {
    const result = await Effect.runPromiseExit(
      SessionStep.limitTool(Effect.never, call, { toolLimits: { timeout: { read: 10 } } }),
    )
    expect(Exit.isFailure(result)).toBe(true)
    if (Exit.isFailure(result)) expect(String(result.cause)).toContain("did not finish within 10 ms")
  })

  test("leaves a call without a limit running to its own result", async () => {
    const run = Effect.succeed({ content: [text("done")] })
    const result = await Effect.runPromise(SessionStep.limitTool(run, call, { toolLimits: { timeout: 0 } }))
    expect(result.content).toEqual([text("done")])
  })

  test("adds the repeat note from the third identical result on", async () => {
    const run = Effect.succeed({ content: [text("same")] })
    const earlier = [completed([text("same")]), completed([text("same")])]
    const third = await Effect.runPromise(SessionStep.limitTool(run, call, { turnMessages: earlier }))
    expect(third.content).toEqual([text("same"), text(ToolLimits.nudge("read", 3))])
    const first = await Effect.runPromise(SessionStep.limitTool(run, call, { turnMessages: [] }))
    expect(first.content).toEqual([text("same")])
  })

  test("does not add the repeat note when repeat_nudge is off", async () => {
    const run = Effect.succeed({ content: [text("same")] })
    const earlier = [completed([text("same")]), completed([text("same")])]
    const result = await Effect.runPromise(
      SessionStep.limitTool(run, call, { toolLimits: { repeat_nudge: false }, turnMessages: earlier }),
    )
    expect(result.content).toEqual([text("same")])
  })
})
