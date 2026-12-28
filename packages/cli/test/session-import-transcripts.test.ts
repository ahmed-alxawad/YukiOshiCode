import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { DateTime, Schema } from "effect"
import { SessionTransfer } from "@yukioshi/schema/session-transfer"
import {
  detect,
  fromClaude,
  fromCodex,
  importTranscript,
  latest,
  readTranscript,
  sanitizeTitle,
  toExport,
  toJson,
} from "../src/commands/handlers/session/import-transcripts"

const fixtures = path.join(import.meta.dir, "fixtures", "session-import")

async function lines(file: string) {
  return (await fs.readFile(path.join(fixtures, file), "utf8"))
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line) as Record<string, unknown>)
}

describe("Claude Code and Codex transcript imports", () => {
  test("detects both transcript formats", async () => {
    expect(detect(await lines("claude.jsonl"))).toBe("claude")
    expect(detect(await lines("codex.jsonl"))).toBe("codex")
    expect(detect([{ hello: "world" }])).toBeUndefined()
  })

  test("converts Claude turns and tool results to 2.6.7 session messages", async () => {
    const conversation = fromClaude(await lines("claude.jsonl"))
    expect(conversation).toMatchObject({
      title: "Repair the sample greeting",
      directory: "/demo/greeting",
      model: "claude-sample-5",
    })
    // The tool result is not something the user said, so the two assistant parts form one turn.
    expect(conversation.turns.map((turn) => turn.role)).toEqual(["user", "assistant"])
    expect(conversation.turns[0]).toMatchObject({
      text: "make the greeting friendlier",
      time: Date.parse("2026-10-01T10:00:00Z"),
    })

    const imported = toExport(conversation, {
      providerID: "anthropic",
      modelID: "claude-sample-5",
      directory: "/demo/greeting",
    })
    expect(imported.info.title).toBe("Repair the sample greeting (from Claude Code)")
    expect(imported.messages.map((message) => message.type)).toEqual(["user", "assistant"])
    const assistant = imported.messages[1]
    expect(assistant?.type).toBe("assistant")
    if (assistant?.type !== "assistant") throw new Error("expected an assistant message")
    expect(assistant.content.map((part) => part.type === "text" ? part.text : "")).toEqual([
      "**Bash** `bun test`\n```\n2 tests passed\n```",
      "Updated the greeting copy.",
    ])
    expect(DateTime.toEpochMillis(imported.info.time.created)).toBe(Date.parse("2026-10-01T10:00:00Z"))
  })

  test("converts Codex text and tool records while removing injected context", async () => {
    const conversation = fromCodex(await lines("codex.jsonl"))
    expect(conversation).toMatchObject({ directory: "/demo/api", model: "gpt-sample" })
    expect(conversation.turns.map((turn) => turn.role)).toEqual(["user", "assistant"])
    expect(conversation.turns[0]).toMatchObject({ text: "add a sample health endpoint" })

    const imported = toExport(conversation, { providerID: "openai", modelID: "gpt-sample", directory: "/demo/api" })
    expect(imported.info.title).toBe("add a sample health endpoint (from Codex)")
    const assistant = imported.messages[1]
    expect(assistant?.type).toBe("assistant")
    if (assistant?.type !== "assistant") throw new Error("expected an assistant message")
    expect(assistant.content.map((part) => part.type === "text" ? part.text : "")).toEqual([
      "**shell** `rg health`\n```\nno sample matches\n```",
      "Added /health.",
    ])
  })

  test("clips long tool output and sanitizes untrusted titles and tool names", () => {
    const conversation = fromClaude([
      { type: "ai-title", aiTitle: "../../private/sample.txt" },
      { type: "user", message: { content: "run the sample tool" } },
      {
        type: "assistant",
        message: {
          content: [
            {
              type: "tool_use",
              id: "t-sample",
              name: "Bash\n# injected heading **bold** `code`",
              input: { command: "run sample" },
            },
          ],
        },
      },
      {
        type: "user",
        message: { content: [{ type: "tool_result", tool_use_id: "t-sample", content: "x".repeat(5_000) }] },
      },
    ])
    const imported = toExport(conversation, { providerID: "anthropic", modelID: "sample", directory: "/demo" })
    expect(imported.info.title).toBe("sample.txt (from Claude Code)")
    const assistant = imported.messages[1]
    expect(assistant?.type).toBe("assistant")
    if (assistant?.type !== "assistant") throw new Error("expected an assistant message")
    const note = assistant.content[0]
    expect(note?.type).toBe("text")
    if (note?.type !== "text") throw new Error("expected a text note")
    expect(note.text).not.toContain("\n#")
    expect(note.text).toContain("(3000 more characters)")
    expect(note.text.length).toBeLessThan(2_200)
  })

  test("reads only synthetic fixture files and rejects paths that are not files", async () => {
    const transcript = await readTranscript(path.join(fixtures, "claude.jsonl"))
    expect(transcript?.source).toBe("claude")
    await expect(readTranscript(fixtures)).rejects.toThrow("Transcript path is not a file")
  })

  test("finds the newest matching local transcript in synthetic directories", async () => {
    const home = await fs.mkdtemp(path.join(os.tmpdir(), "yk-sample-import-"))
    try {
      const claudeFolder = path.join(home, ".claude", "projects", "-demo-greeting")
      await fs.mkdir(claudeFolder, { recursive: true })
      const older = path.join(claudeFolder, "sample-old.jsonl")
      const newer = path.join(claudeFolder, "sample-new.jsonl")
      await fs.writeFile(older, "{}")
      await fs.writeFile(newer, "{}")
      await fs.utimes(older, new Date(2020, 1, 1), new Date(2020, 1, 1))
      expect(await latest("claude", "/demo/greeting", home)).toBe(newer)

      const codexFolder = path.join(home, ".codex", "sessions", "2026", "10", "02")
      await fs.mkdir(codexFolder, { recursive: true })
      const wrongProject = path.join(codexFolder, "rollout-sample-a.jsonl")
      const matching = path.join(codexFolder, "rollout-sample-b.jsonl")
      await fs.writeFile(wrongProject, JSON.stringify({ type: "session_meta", payload: { cwd: "/other/demo" } }))
      await fs.writeFile(matching, JSON.stringify({ type: "session_meta", payload: { cwd: "/demo/api" } }))
      expect(await latest("codex", "/demo/api", home)).toBe(matching)
      expect(await latest("codex", "/no/sample", home)).toBeUndefined()
    } finally {
      await fs.rm(home, { recursive: true, force: true })
    }
  })

  test("sanitizes a path-like title", () => {
    expect(sanitizeTitle("../../private/sample.txt")).toBe("sample.txt")
  })
})

describe("importTranscript", () => {
  test("turns a synthetic Claude transcript into session data for the given folder", async () => {
    const { data } = await importTranscript("claude", path.join(fixtures, "claude.jsonl"), "/demo/greeting")
    expect(data.info.title).toBe("Repair the sample greeting (from Claude Code)")
    expect(String(data.info.location.directory)).toBe("/demo/greeting")
    expect({ providerID: String(data.info.model?.providerID), id: String(data.info.model?.id) }).toEqual({
      providerID: "anthropic",
      id: "claude-sample-5",
    })
    expect(data.messages.length).toBeGreaterThan(0)
  })

  test("sends data the server's import endpoint accepts", async () => {
    const { data } = await importTranscript("claude", path.join(fixtures, "claude.jsonl"), "/demo/greeting")
    const body = JSON.parse(toJson(data))
    expect(typeof body.info.time.created).toBe("number")
    expect(Schema.decodeUnknownSync(SessionTransfer.Data)(body).messages).toHaveLength(data.messages.length)
  })

  test("refuses a transcript of the other source", async () => {
    await expect(importTranscript("claude", path.join(fixtures, "codex.jsonl"), "/demo/api")).rejects.toThrow(
      "is a Codex transcript, not a Claude Code one.",
    )
  })

  test("uses the configured model over the transcript model", async () => {
    const { data } = await importTranscript("claude", path.join(fixtures, "claude.jsonl"), "/demo/greeting", "openai/gpt-test")
    expect({ providerID: String(data.info.model?.providerID), id: String(data.info.model?.id) }).toEqual({
      providerID: "openai",
      id: "gpt-test",
    })
  })

  test("says when the file does not exist", async () => {
    const missing = path.join(fixtures, "missing.jsonl")
    await expect(importTranscript("codex", missing, "/demo/api")).rejects.toThrow(`File not found: ${missing}`)
  })
})
