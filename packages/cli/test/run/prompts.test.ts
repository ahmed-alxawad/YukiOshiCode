import { expect, test } from "bun:test"
import { Readable } from "node:stream"
import {
  BATCH_MAX_PROMPTS,
  INTERRUPTED_EXIT,
  PROMPT_LINE_MAX_BYTES,
  PromptLineError,
  parsePromptFile,
  parsePromptLine,
  readPromptLines,
  runPrompts,
  type PromptResult,
} from "../../src/run/prompts"

const lineError = (action: () => unknown) => {
  try {
    action()
  } catch (error) {
    return error instanceof PromptLineError ? error : undefined
  }
  return undefined
}

test("a line is one JSON object with only a prompt", () => {
  expect(parsePromptLine('{"prompt":"explain this"}', 1)).toBe("explain this")
  expect(parsePromptLine("   ", 2)).toBeUndefined()
})

test("a bad line is refused with its line number", () => {
  expect(lineError(() => parsePromptLine("{not json", 4))?.line).toBe(4)
  expect(lineError(() => parsePromptLine("{not json", 4))?.message).toContain("line 4:")
  expect(lineError(() => parsePromptLine('"just text"', 3))?.message).toContain("only a \"prompt\" key")
  expect(lineError(() => parsePromptLine('{"prompt":""}', 5))?.message).toContain("non-empty string")
  expect(lineError(() => parsePromptLine('{"prompt":3}', 6))?.message).toContain("non-empty string")
})

test("a line cannot set flags, permissions or a directory", () => {
  for (const extra of ['"auto":true', '"mode":"auto-all"', '"dir":"/etc"', '"command":"compact"', '"maxCost":99']) {
    expect(lineError(() => parsePromptLine(`{"prompt":"hi",${extra}}`, 1))?.message).toContain("only a \"prompt\" key")
  }
})

test("a line over the size limit is refused before it is parsed", () => {
  const long = JSON.stringify({ prompt: "x".repeat(PROMPT_LINE_MAX_BYTES) })
  expect(lineError(() => parsePromptLine(long, 7))?.message).toBe(`line 7: longer than ${PROMPT_LINE_MAX_BYTES / 1024} KB`)
})

test("a batch file is checked whole: one bad line runs nothing", () => {
  const error = lineError(() => parsePromptFile('{"prompt":"one"}\n{"prompt":"two"}\nbroken\n{"prompt":"four"}'))
  expect(error?.line).toBe(3)
  expect(parsePromptFile('{"prompt":"one"}\r\n\n{"prompt":"two"}\n')).toEqual(["one", "two"])
})

test("a batch file holds a bounded number of prompts", () => {
  const text = Array.from({ length: BATCH_MAX_PROMPTS + 1 }, (_, i) => `{"prompt":"${i}"}`).join("\n")
  expect(lineError(() => parsePromptFile(text))?.line).toBe(BATCH_MAX_PROMPTS + 1)
})

test("prompts run one after another, in file order", async () => {
  const order: string[] = []
  const code = await runPrompts({
    prompts: ["a", "b", "c"],
    signal: new AbortController().signal,
    runOne: async (prompt): Promise<PromptResult> => {
      order.push(`start ${prompt}`)
      await Bun.sleep(1)
      order.push(`end ${prompt}`)
      return { exitCode: 0, cost: 0 }
    },
  })
  expect(code).toBe(0)
  expect(order).toEqual(["start a", "end a", "start b", "end b", "start c", "end c"])
})

test("the spending limit is shared by the prompts and stops the batch", async () => {
  const budgets: (number | undefined)[] = []
  const started: string[] = []
  const code = await runPrompts({
    prompts: ["a", "b", "c", "d"],
    signal: new AbortController().signal,
    maxCost: 1,
    runOne: async (prompt, budget) => {
      started.push(prompt)
      budgets.push(budget.maxCost)
      return { exitCode: 0, cost: 0.4 }
    },
  })
  expect(code).toBe(6)
  expect(started).toEqual(["a", "b", "c"])
  expect(budgets).toEqual([1, 0.6, expect.any(Number)])
})

test("a prompt that stops at the limit ends the batch with the spending exit code", async () => {
  const started: string[] = []
  const code = await runPrompts({
    prompts: ["a", "b"],
    signal: new AbortController().signal,
    maxCost: 5,
    runOne: async (prompt) => {
      started.push(prompt)
      return { exitCode: 6, cost: 5 }
    },
  })
  expect(code).toBe(6)
  expect(started).toEqual(["a"])
})

test("a per-prompt stop or failure does not stop the rest, and the first code is kept", async () => {
  const started: string[] = []
  const codes = [7, 1, 0]
  const code = await runPrompts({
    prompts: ["a", "b", "c"],
    signal: new AbortController().signal,
    runOne: async (prompt) => {
      started.push(prompt)
      return { exitCode: codes.shift()!, cost: 0 }
    },
  })
  expect(started).toEqual(["a", "b", "c"])
  expect(code).toBe(7)
})

test("an interrupt stops the batch and no further prompt starts", async () => {
  const controller = new AbortController()
  const started: string[] = []
  const code = await runPrompts({
    prompts: ["a", "b", "c"],
    signal: controller.signal,
    runOne: async (prompt) => {
      started.push(prompt)
      controller.abort()
      return { exitCode: 1, cost: 0 }
    },
  })
  expect(code).toBe(INTERRUPTED_EXIT)
  expect(started).toEqual(["a"])
})

test("a stream yields each line's prompt as it arrives and stops at a bad line", async () => {
  const input = Readable.from([Buffer.from('{"prompt":"one"}\n\n{"prompt":"two"}\nnope\n{"prompt":"four"}\n')])
  const seen: string[] = []
  const error = await (async () => {
    try {
      for await (const prompt of readPromptLines(input, new AbortController().signal)) seen.push(prompt)
    } catch (caught) {
      return caught
    }
    return undefined
  })()
  expect(seen).toEqual(["one", "two"])
  expect(error).toBeInstanceOf(PromptLineError)
  expect((error as PromptLineError).line).toBe(4)
})

test("a stream ends when the signal aborts", async () => {
  const controller = new AbortController()
  const input = new Readable({ read() {} })
  input.push('{"prompt":"one"}\n')
  const seen: string[] = []
  const reading = (async () => {
    for await (const prompt of readPromptLines(input, controller.signal)) {
      seen.push(prompt)
      controller.abort()
    }
  })()
  await reading
  expect(seen).toEqual(["one"])
  input.destroy()
})
