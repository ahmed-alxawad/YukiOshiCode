// Golden colours of the session view. The real TypeScript session renders each made-up scenario
// from scenarios.json (plus one extra "syntax" scenario, below) in a test terminal, against a mock
// server. Every cell of the transcript box is recorded with its text, foreground, background and
// attributes, so a Rust renderer can be checked for colour as well as for text.
//
// Run it from packages/tui, with the test preloads, after copying this file into
// packages/tui/test/ (the imports are relative to that folder), then delete the copy:
//   cp <crate>/tests/golden/view/make_colors.ts packages/tui/test/zz-view-colors.test.tsx
//   bun test zz-view-colors.test.tsx
import "../../core/test/preload"
import { expect, test } from "bun:test"
import { readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { ScrollBoxRenderable, type CapturedLine, type Renderable } from "@opentui/core"
import { createTestRenderer, type TestRendererSetup } from "@opentui/core/testing"
import { Effect, FileSystem } from "effect"
import { Global } from "@yukioshi/util/global"
import type { SessionMessageInfo } from "@yukioshi/client"
import { createEventStream, createFetch, directory, json } from "./fixture/tui-client"
import { tmpdir } from "./fixture/fixture"
import { waitForHighlightedFrame } from "./fixture/frame"

// The copy lives in packages/tui/test, so the golden folder is three levels up and into crates.
const GOLDEN = path.resolve(import.meta.dir, "../../../crates/tui/tests/golden/view")
const WIDTHS = [40, 80]
const HEIGHT = 30
const SESSION_ID = "ses_view_colors"

type Scenario = { name: string; messages?: Entry[]; generated?: { pairs: number } }
type Entry = { user: string } | { assistant: Assistant }
type Assistant = { agent: string; model: string; duration_ms: number; parts: Part[] }
type Part =
  | { text: string }
  | { tool: string; status: "completed" | "error"; error?: string; input: Record<string, unknown>; output: string; metadata: Record<string, unknown> }

type Case = { scenario: string; width: number; position: "bottom" | "top" }
type Span = [string, string, string, number]
type Cell = { ch: string; fg: string; bg: string; attributes: number }

const scenarios = JSON.parse(readFileSync(path.join(GOLDEN, "scenarios.json"), "utf8")) as Scenario[]
const outPath = path.join(GOLDEN, "colors.json")

// The one scenario that is not in scenarios.json: markdown and highlighted code in many languages.
const syntaxScenario: Scenario = {
  name: "syntax",
  messages: [
    { user: "Show me the markdown and code blocks." },
    {
      assistant: {
        agent: "build",
        model: "fixture/fixture",
        duration_ms: 3000,
        parts: [
          {
            text: [
              "## Syntax check",
              "",
              "Plain text with **bold words**, *italic words* and `inline code`. A [link](https://example.com/docs) too.",
              "",
              "- first item",
              "- second item with `code`",
              "",
              "> A quoted note about the sample.",
              "",
              "| Name | Count |",
              "| --- | --- |",
              "| alpha | 1 |",
              "| beta | 22 |",
              "",
              "```typescript",
              "const total: number = [1, 2, 3].reduce((sum, n) => sum + n, 0)",
              "```",
              "",
              "```javascript",
              "export const add = (a, b) => a + b",
              "```",
              "",
              "```python",
              "def greet(name: str) -> str:",
              "    return f\"hello {name}\"",
              "```",
              "",
              "```rust",
              "fn main() {",
              "    let items: Vec<u32> = (1..4).collect();",
              "    println!(\"{:?}\", items);",
              "}",
              "```",
              "",
              "```go",
              "package main",
              "",
              "import \"fmt\"",
              "",
              "func main() { fmt.Println(\"hi\") }",
              "```",
              "",
              "```bash",
              "for f in *.txt; do echo \"$f\"; done",
              "```",
              "",
              "```json",
              "{\"name\": \"sample\", \"count\": 3, \"tags\": [\"a\", \"b\"]}",
              "```",
              "",
              "```zzlang",
              "frob the widget twice",
              "```",
              "",
              "The last line closes the sample.",
            ].join("\n"),
          },
        ],
      },
    },
  ],
}

const allScenarios = [...scenarios, syntaxScenario]

// The same made-up long conversation the Rust test builds: 24 question and answer pairs.
function longScenario(): Entry[] {
  const entries: Entry[] = []
  for (let i = 1; i <= 24; i++) {
    entries.push({ user: `Question ${i}: what does step ${i} of the plan change?` })
    entries.push({
      assistant: {
        agent: "build",
        model: "fixture/fixture",
        duration_ms: 800,
        parts: [{ text: `Step ${i} changes the parser so that it handles case ${i}. It is covered by test ${i}.` }],
      },
    })
  }
  return entries
}

function entriesOf(scenario: Scenario): Entry[] {
  if (scenario.generated) return longScenario()
  return scenario.messages ?? []
}

const toolNames: Record<string, string> = {
  read: "read",
  grep: "grep",
  glob: "glob",
  shell: "shell",
  edit: "edit",
}

// Turns the scenario into the server's message list, oldest first.
function serverMessages(entries: Entry[]): SessionMessageInfo[] {
  const messages: SessionMessageInfo[] = []
  let clock = 0
  entries.forEach((entry, index) => {
    if ("user" in entry) {
      // A turn starts where its prompt was created, so its duration is the assistant's completion minus that.
      messages.push({ type: "user", id: `user-${index}`, text: entry.user, time: { created: clock } } as SessionMessageInfo)
      return
    }
    const assistant = entry.assistant
    const created = clock
    const content = assistant.parts.map((part, partIndex) => {
      const id = `part-${index}-${partIndex}`
      if ("text" in part) return { type: "text", id, text: part.text }
      const name = toolNames[part.tool] ?? part.tool
      const state =
        part.status === "error"
          ? {
              status: "error",
              error: { message: part.error ?? "" },
              input: part.input,
              content: part.output ? [{ type: "text", text: part.output }] : [],
              metadata: part.metadata,
            }
          : {
              status: "completed",
              input: part.input,
              content: part.output ? [{ type: "text", text: part.output }] : [],
              metadata: part.metadata,
            }
      return { type: "tool", id, name, time: { created, completed: created + 1 }, state }
    })
    clock += assistant.duration_ms
    messages.push({
      type: "assistant",
      id: `assistant-${index}`,
      agent: assistant.agent,
      model: { providerID: "fixture", id: "fixture" },
      finish: "stop",
      time: { created, completed: clock },
      content,
    } as unknown as SessionMessageInfo)
    clock += 1000
  })
  return messages
}

function lastText(entries: Entry[]) {
  const last = entries.at(-1)
  if (!last) return ""
  if ("user" in last) return last.user
  const part = last.assistant.parts.at(-1)
  if (!part || !("text" in part)) return ""
  return part.text
}

// The transcript's scroll box, the same search as make.ts.
function transcriptScroll(setup: TestRendererSetup): ScrollBoxRenderable {
  const find = (node: Renderable): ScrollBoxRenderable | undefined => {
    const own = node instanceof ScrollBoxRenderable && node.viewport.height > 2 ? node : undefined
    const inner = node.getChildren().map((child) => find(child as Renderable)).filter(Boolean)
    const all = [own, ...inner].filter((item): item is ScrollBoxRenderable => item !== undefined)
    return all.sort((a, b) => b.viewport.height - a.viewport.height)[0]
  }
  const scroll = find(setup.renderer.root)
  if (!scroll) throw new Error("Missing transcript")
  return scroll
}

function hex(channel: number) {
  return Math.min(255, Math.max(0, Math.round(channel))).toString(16).padStart(2, "0")
}

function colorHex(color: { toInts(): [number, number, number, number] }) {
  const [r, g, b, a] = color.toInts()
  return `#${hex(r)}${hex(g)}${hex(b)}${hex(a)}`
}

// One entry per code point of a captured line, so the columns match the character frame.
function cellsOf(line: CapturedLine | undefined): Cell[] {
  const cells: Cell[] = []
  for (const span of line?.spans ?? []) {
    const fg = colorHex(span.fg)
    const bg = colorHex(span.bg)
    for (const ch of Array.from(span.text)) cells.push({ ch, fg, bg, attributes: span.attributes })
  }
  return cells
}

// Joins neighbouring cells with the same colours and attributes into one span.
function mergeCells(cells: Cell[]): Span[] {
  const spans: Span[] = []
  let last: Cell | undefined
  for (const cell of cells) {
    const previous = spans.at(-1)
    if (previous && last && last.fg === cell.fg && last.bg === cell.bg && last.attributes === cell.attributes) {
      previous[0] += cell.ch
    } else {
      spans.push([cell.ch, cell.fg, cell.bg, cell.attributes])
    }
    last = cell
  }
  return spans
}

// The transcript's rows with their colours. Trailing blanks on the box's background are dropped, as make.ts trims text.
function transcriptRows(setup: TestRendererSetup) {
  const scroll = transcriptScroll(setup)
  const { x, y, width, height } = scroll.viewport
  const lines = setup.captureSpans().lines
  const chars = setup.captureCharFrame().split("\n")
  const background = cellsOf(lines[y])[x]?.bg
  const rows = Array.from({ length: height }, (_, row) => {
    const cells = cellsOf(lines[y + row]).slice(x, x + width)
    const text = cells.map((cell) => cell.ch).join("").trimEnd()
    const expected = Array.from(chars[y + row] ?? "").slice(x, x + width).join("").trimEnd()
    if (text !== expected) throw new Error(`Colour text differs from the character frame on row ${row}`)
    while (cells.length > 0) {
      const last = cells.at(-1)!
      if (last.ch !== " " || last.bg !== background || last.attributes !== 0) break
      cells.pop()
    }
    return mergeCells(cells)
  })
  return { rows, scrollHeight: scroll.scrollHeight, viewport: height }
}

// Colours are final once the recorded cells stay the same for a quiet spell of renders. Markdown
// code fences are highlighted by a worker after the frame that shows them, so one repeat is not enough.
const QUIET_RENDERS = 8
const MAX_RENDERS = 120

async function settledRows(setup: TestRendererSetup, marker?: string) {
  await waitForHighlightedFrame(setup, (frame) => marker === undefined || frame.includes(marker))
  let previous = JSON.stringify(transcriptRows(setup).rows)
  let quiet = 0
  for (let round = 0; round < MAX_RENDERS; round++) {
    await Bun.sleep(150)
    await setup.renderOnce()
    await waitForHighlightedFrame(setup, (frame) => marker === undefined || frame.includes(marker))
    const current = transcriptRows(setup)
    const serialised = JSON.stringify(current.rows)
    quiet = serialised === previous ? quiet + 1 : 0
    previous = serialised
    if (quiet >= QUIET_RENDERS) return current
  }
  throw new Error("Colours did not settle")
}

async function renderCase(scenario: Scenario, width: number, position: "bottom" | "top") {
  const entries = entriesOf(scenario)
  const messages = serverMessages(entries)
  const session = {
    id: SESSION_ID,
    title: "View colours",
    projectID: "proj_view",
    location: { directory },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    time: { created: 0, updated: 0 },
  }
  await using state = await tmpdir()
  const setup = await createTestRenderer({ width, height: HEIGHT, kittyKeyboard: true })
  await setup.renderer.setupTerminal()
  setup.renderer.start()
  const calls = createFetch((url) => {
    if (url.pathname === "/api/session") return json({ data: [session], cursor: {} })
    if (url.pathname === `/api/session/${SESSION_ID}`) return json({ data: session })
    if (url.pathname === `/api/session/${SESSION_ID}/message`) return json({ data: messages.toReversed(), cursor: {} })
    if (url.pathname === `/api/session/${SESSION_ID}/inbox` || url.pathname === `/api/session/${SESSION_ID}/permission`)
      return json({ data: [] })
  }, createEventStream())
  const server = Bun.serve({ port: 0, idleTimeout: 0, fetch: (request) => calls.fetch(request) })
  const { run } = await import("../src/app")
  const ready = Promise.withResolvers<void>()
  const task = Effect.runPromise(
    run({
      app: { name: "test", version: "test", channel: "test" },
      server: { endpoint: { url: server.url.toString() } },
      config: {
        get: async () => ({ animations: false, tabs: { enabled: false }, session: { verbosity: "high" } }),
        update: async () => ({}),
      },
      packages: { prepare: async () => ({ directory: "" }) },
      args: { sessionID: SESSION_ID },
      terminalHandoff: async () => ({ renderer: setup.renderer, mode: "dark", complete: ready.resolve }),
      log: () => {},
    }).pipe(Effect.provide(Global.layerWith({ state: state.path })), Effect.provide(FileSystem.layerNoop({}))),
  )
  try {
    await Promise.race([ready.promise, task])
    const finalText = lastText(entries)
    // A turn that ends in a tool has no text to wait for; its footer shows the agent name.
    // The marker is the start of the last line, since a multi-line text is wrapped on screen.
    const lastLine = finalText.split("\n").filter((line) => line.trim() !== "").at(-1) ?? ""
    const marker = lastLine ? lastLine.slice(0, 20) : "Build"
    await waitForHighlightedFrame(setup, (frame) => frame.includes(marker))
    if (position === "bottom") return await settledRows(setup, marker)
    const scroll = transcriptScroll(setup)
    for (let tick = 0; tick < 600 && scroll.scrollTop > 0; tick++) {
      await setup.mockMouse.scroll(scroll.viewport.x + 2, scroll.viewport.y + 2, "up")
      await setup.renderOnce()
    }
    // The pointer must not rest on a message, which would draw its hover colour.
    await setup.mockMouse.moveTo(0, 0)
    await setup.renderOnce()
    return await settledRows(setup)
  } finally {
    setup.renderer.destroy()
    await task
    await server.stop()
  }
}

const cases: Case[] = []
for (const scenario of allScenarios) {
  for (const width of WIDTHS) {
    cases.push({ scenario: scenario.name, width, position: "bottom" })
    if (scenario.name === "long" || scenario.name === "tools" || scenario.name === "syntax") cases.push({ scenario: scenario.name, width, position: "top" })
  }
}

test("writes the session colours of the scenarios", async () => {
  const lines: string[] = []
  for (const item of cases) {
    const scenario = allScenarios.find((candidate) => candidate.name === item.scenario)!
    const frame = await renderCase(scenario, item.width, item.position)
    const record = {
      scenario: item.scenario,
      width: item.width,
      position: item.position,
      height: frame.viewport,
      ...(item.scenario === "syntax" ? { messages: scenario.messages } : {}),
      rows: frame.rows,
    }
    lines.push(JSON.stringify(record))
  }
  writeFileSync(outPath, `{"cases":[\n${lines.join(",\n")}\n]}\n`)
  expect(lines.length).toBe(cases.length)
}, 900_000)
