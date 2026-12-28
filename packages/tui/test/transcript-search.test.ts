import { expect, test } from "bun:test"
import type { SessionMessageInfo } from "@yukioshi/client"
import { findTranscriptHits } from "../src/routes/session/transcript-search"

const user = (id: string, text: string) => ({ id, type: "user", text, time: { created: 1 } }) as unknown as SessionMessageInfo
const shell = (id: string, command: string) => ({ id, type: "shell", command, time: { created: 2 } }) as unknown as SessionMessageInfo
const assistant = (id: string, content: unknown[]) =>
  ({ id, type: "assistant", content, time: { created: 3 } }) as unknown as SessionMessageInfo
const text = (value: string) => ({ type: "text", text: value })
const tool = (name: string, input: Record<string, unknown> = {}) => ({ type: "tool", name, state: { status: "completed", input } })

const transcript = [
  user("u1", "Please fix the Build script"),
  assistant("a1", [text("The build failed on a missing import."), tool("bash", { command: "bun run build" })]),
  shell("s1", "git status"),
  assistant("a2", [tool("read", { filePath: "src/app.ts" })]),
  user("u2", "Thanks, now write a changelog"),
]

test("an empty query lists every message with text, newest first, and sends nothing", () => {
  const hits = findTranscriptHits(transcript, "")
  expect(hits.map((hit) => hit.messageID)).toEqual(["u2", "a2", "s1", "a1", "u1"])
  expect(hits[0]?.snippet).toBe("Thanks, now write a changelog")
})

test("words match case-insensitively and every word must occur in the message", () => {
  expect(findTranscriptHits(transcript, "BUILD").map((hit) => hit.messageID)).toEqual(["a1", "u1"])
  expect(findTranscriptHits(transcript, "build missing").map((hit) => hit.messageID)).toEqual(["a1"])
  expect(findTranscriptHits(transcript, "  build   script  ").map((hit) => hit.messageID)).toEqual(["u1"])
  expect(findTranscriptHits(transcript, "nothing here")).toEqual([])
})

test("tool names, their commands and shell commands are searchable", () => {
  expect(findTranscriptHits(transcript, "bun run").map((hit) => hit.messageID)).toEqual(["a1"])
  expect(findTranscriptHits(transcript, "src/app").map((hit) => hit.messageID)).toEqual(["a2"])
  expect(findTranscriptHits(transcript, "git").map((hit) => hit.messageID)).toEqual(["s1"])
})

test("a snippet keeps the hit with a little text around it", () => {
  const long = `${"alpha ".repeat(40)}needle ${"omega ".repeat(40)}`
  const [hit] = findTranscriptHits([user("u1", long)], "needle")
  expect(hit?.snippet.includes("needle")).toBe(true)
  expect(hit?.snippet.startsWith("...")).toBe(true)
  expect(hit?.snippet.endsWith("...")).toBe(true)
  expect(hit!.snippet.length).toBeLessThan(140)
})

test("snippets are plain: control characters are escaped", () => {
  const [hit] = findTranscriptHits([user("u1", "color \u001b[31mred needle")], "needle")
  expect(hit?.snippet).toBe("color \\x1b[31mred needle")
})

test("messages without searchable text are skipped", () => {
  expect(findTranscriptHits([assistant("a1", []), user("u1", "  ")], "")).toEqual([])
})
