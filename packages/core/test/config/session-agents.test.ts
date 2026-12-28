import { afterAll, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "fs"
import os from "os"
import path from "path"
import { parseSessionAgents, MAX_BYTES } from "@yukioshi/core/config/session-agents"

const dir = mkdtempSync(path.join(os.tmpdir(), "yukioshi-session-agents-"))
afterAll(() => rmSync(dir, { recursive: true, force: true }))

describe("parseSessionAgents", () => {
  test("accepts an inline JSON object and returns the checked JSON", () => {
    const text = parseSessionAgents('{"scout":{"prompt":"Find the file.","description":"Finds files"}}')
    expect(JSON.parse(text)).toEqual({ scout: { prompt: "Find the file.", description: "Finds files" } })
  })

  test("reads a JSON file given as a path", () => {
    const file = path.join(dir, "agents.json")
    writeFileSync(file, '{"reviewer":{"prompt":"Review the diff."}}')
    expect(JSON.parse(parseSessionAgents("agents.json", dir))).toEqual({ reviewer: { prompt: "Review the diff." } })
  })

  test("refuses an agent without a prompt, with the reason", () => {
    expect(() => parseSessionAgents('{"bad":{"description":"no prompt"}}')).toThrow(
      '--agents: agent "bad" is not valid: needs a non-empty "prompt" (the system prompt)',
    )
  })

  test("refuses invalid JSON and a missing file", () => {
    expect(() => parseSessionAgents('{"a":')).toThrow("--agents: invalid JSON")
    expect(() => parseSessionAgents("missing.json", dir)).toThrow("is neither a JSON object nor a readable file")
  })

  test("refuses a value over 64 KB", () => {
    const big = JSON.stringify({ a: { prompt: "x".repeat(MAX_BYTES) } })
    expect(() => parseSessionAgents(big)).toThrow("larger than 64 KB")
  })
})
