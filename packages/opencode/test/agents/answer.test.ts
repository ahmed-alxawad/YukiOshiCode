import { describe, expect, test } from "bun:test"
import type { FileChange, JobResult } from "@yukioshi/agents"
import { briefAnswer, TEXT_LIMIT } from "../../src/agents/answer"
import { job } from "./stand-in"

// The model reads these answers on every call, so their size is part of the cost of a job.

const result = (overrides: Partial<JobResult> = {}): JobResult => ({
  job: "job-1",
  state: "done",
  text: null,
  structured: null,
  files: [],
  tokens: { input: 0, output: 0, cache_read: 0, cache_write: 0, cost_usd: null },
  error: null,
  ...overrides,
})

describe("agents tool answers", () => {
  test("start, send and stop answer one short line of plain text", () => {
    for (const action of ["start", "send", "stop"] as const) {
      const answer = briefAnswer(action, job({ id: "job-1", agent: "claude", state: "working", title: "tests" }))
      expect(answer).toBe("job-1  claude  working  tests")
      expect(answer.length).toBeLessThan(400)
    }
  })

  test("a job that needs an answer names the request to answer", () => {
    const answer = briefAnswer(
      "wait",
      [job({ state: "waiting", requests: [{ id: "req-7", kind: "permission", title: "run the tests", detail: null, action: "command", target: "bun test", options: [] }] })],
    )
    expect(answer).toContain("needs an answer: run the tests (request req-7)")
    expect(answer).not.toContain("{")
  })

  test("wait answers one line per job, with no empty fields", () => {
    const answer = briefAnswer("wait", [job({ id: "job-1" }), job({ id: "job-2", state: "done", error: "limit reached" })])
    expect(answer.split("\n")).toHaveLength(3)
    expect(answer).toContain("error: limit reached")
    expect(answer).not.toContain("null")
  })

  test("read cuts a long result to about 1,000 tokens and names the way to the whole text", () => {
    const long = "x".repeat(20_000)
    const answer = briefAnswer("read", [job({ id: "job-1", state: "done" }), result({ text: long })])
    expect(answer.length).toBeLessThan(TEXT_LIMIT + 400)
    expect(answer).toContain("yukioshi agents result job-1")
  })

  test("read keeps a short result whole", () => {
    const answer = briefAnswer("read", [job({ id: "job-1", state: "done" }), result({ text: "fixed the bug" })])
    expect(answer).toContain("fixed the bug")
    expect(answer).not.toContain("yukioshi agents result")
  })

  test("read lists at most 20 changed files and says how many were left out", () => {
    const files: FileChange[] = Array.from({ length: 45 }, (_, i) => ({ path: `src/file-${i}.ts`, kind: "changed" }))
    const answer = briefAnswer("read", [job({ state: "done" }), result({ files })])
    expect(answer.split("\n").filter((line) => line.startsWith("changed "))).toHaveLength(20)
    expect(answer).toContain("25 more files")
  })

  test("a whole read stays under 1,500 tokens even with the largest result", () => {
    const files: FileChange[] = Array.from({ length: 500 }, (_, i) => ({ path: `src/very/deep/file-${i}.ts`, kind: "added" }))
    const answer = briefAnswer("read", [job({ state: "done" }), result({ text: "y".repeat(200_000), files })])
    expect(answer.length / 4).toBeLessThan(1500)
  })
})
