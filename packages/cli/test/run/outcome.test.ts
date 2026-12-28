import { describe, expect, test } from "bun:test"
import { mkdtemp, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { EXIT, checkAnswer, dollars, goalExitCode, readOutputSchema } from "../../src/run/outcome"

const schema = { type: "object", required: ["count"], properties: { count: { type: "integer", minimum: 0 } } }

describe("run outcome", () => {
  test("exit codes match the documented values", () => {
    expect(EXIT).toEqual({ ok: 0, error: 1, goalBlocked: 3, goalRounds: 4, maxTurns: 5, maxCost: 6, timeout: 7 })
  })

  test("a goal that paused during the run gives its exit code", () => {
    const paused = { status: "paused", updatedAt: 200 } as const
    expect(goalExitCode({ ...paused, pause: "blocked" }, 100)).toBe(EXIT.goalBlocked)
    expect(goalExitCode({ ...paused, pause: "rounds" }, 100)).toBe(EXIT.goalRounds)
    expect(goalExitCode({ ...paused, pause: "refused" }, 100)).toBe(EXIT.goalBlocked)
  })

  test("a goal paused before the run, still active, done or without a kind gives no goal code", () => {
    expect(goalExitCode({ status: "paused", updatedAt: 50, pause: "rounds" }, 100)).toBeUndefined()
    expect(goalExitCode({ status: "active", updatedAt: 200 }, 100)).toBeUndefined()
    expect(goalExitCode({ status: "complete", updatedAt: 200 }, 100)).toBeUndefined()
    expect(goalExitCode({ status: "paused", updatedAt: 200, pause: "error" }, 100)).toBeUndefined()
    expect(goalExitCode(null, 100)).toBeUndefined()
  })

  test("checkAnswer accepts a fenced or bare JSON answer that matches", () => {
    expect(checkAnswer(schema, '{"count": 2}')).toEqual({ value: { count: 2 } })
    expect(checkAnswer(schema, '```json\n{"count": 2}\n```')).toEqual({ value: { count: 2 } })
  })

  test("checkAnswer reports prose, a wrong type and a missing key", () => {
    expect(checkAnswer(schema, "two")).toEqual({
      problem: "The model did not give an answer matching --output-schema.",
    })
    expect(checkAnswer(schema, '{"count": -1}')).toEqual({
      problem: "The model's answer does not match --output-schema: $.count must be at least 0.",
    })
    expect(checkAnswer(schema, "{}")).toEqual({
      problem: "The model's answer does not match --output-schema: $ is missing \"count\".",
    })
  })

  test("readOutputSchema reads inline JSON and rejects remote references", async () => {
    expect(await readOutputSchema('{"type":"object"}')).toEqual({ type: "object" })
    await expect(readOutputSchema('{"$ref":"https://example.com/s.json"}')).rejects.toThrow("remote or external")
    const dir = await mkdtemp(path.join(os.tmpdir(), "outcome-"))
    await writeFile(path.join(dir, "list.json"), "[1]")
    await expect(readOutputSchema("list.json", dir)).rejects.toThrow("must be a JSON Schema object")
  })

  test("readOutputSchema reads a file relative to the directory", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "outcome-"))
    await writeFile(path.join(dir, "schema.json"), '{"type":"array"}')
    expect(await readOutputSchema("schema.json", dir)).toEqual({ type: "array" })
  })

  test("dollars shows four decimals below one dollar", () => {
    expect(dollars(0.5)).toBe("$0.5000")
    expect(dollars(2)).toBe("$2.00")
  })
})
