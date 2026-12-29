// Golden whole-screen views of the session. The real TypeScript session renders each made-up scenario
// below in a test terminal, against a mock server, and records every row of the screen with its text,
// colours and attributes. Each case also keeps the exact JSON the mock server returned for messages and
// permissions, so a Rust test can serve the same data and compare the screen.
//
// Run it from packages/tui, with the test preloads, after copying this file into
// packages/tui/test/ (the imports are relative to that folder), then delete the copy:
//   cp <crate>/tests/golden/view/make_states.ts packages/tui/test/zz-view-states.test.tsx
//   bun test zz-view-states.test.tsx
import "../../core/test/preload"
import { expect, test } from "bun:test"
import { writeFileSync } from "node:fs"
import path from "node:path"
import { ScrollBoxRenderable, type CapturedLine, type Renderable } from "@opentui/core"
import { createTestRenderer, type TestRendererSetup } from "@opentui/core/testing"
import { Effect, FileSystem } from "effect"
import { Global } from "@yukioshi/util/global"
import type { PermissionRequest, SessionMessageInfo } from "@yukioshi/client"
import { createEventStream, createFetch, directory, json } from "./fixture/tui-client"
import { tmpdir } from "./fixture/fixture"
import { waitForHighlightedFrame } from "./fixture/frame"

// The copy lives in packages/tui/test, so the golden folder is three levels up and into crates.
const GOLDEN = path.resolve(import.meta.dir, "../../../crates/tui/tests/golden/view")
const SESSION_ID = "ses_view_states"
const outPath = path.join(GOLDEN, "states.json")

type Span = [string, string, string, number]
type Cell = { ch: string; fg: string; bg: string; attributes: number }

type Permission = { action: string; resources: string[]; metadata?: Record<string, unknown> }
type Part =
  | { text: string }
  | {
      tool: string
      status: "running" | "completed" | "error"
      error?: string
      input: Record<string, unknown>
      output?: string
      metadata?: Record<string, unknown>
      permission?: Permission
    }
type Entry = { user: string } | { assistant: Assistant }
type Assistant = { agent: string; model: string; duration_ms: number; parts: Part[]; error?: { type: string; message: string } }

type Scenario = { name: string; marker: string; entries: Entry[] }
type Position = "bottom" | "top" | "collapsed" | "expanded"
type Case = { scenario: string; variant?: string; width: number; height: number; position: Position; marker?: string }

const FIRST = "fixture/fixture"
const assistant = (duration_ms: number, parts: Part[], error?: Assistant["error"]): Entry => ({
  assistant: { agent: "build", model: FIRST, duration_ms, parts, error },
})

// The shell output of 40 lines, made up.
const reportOutput = Array.from({ length: 40 }, (_, index) => `report line ${String(index + 1).padStart(2, "0")} ok`).join("\n")

// Patches of the edit diffs. Each is one edit tool call's file in its metadata.
const lexerPatch = [
  "--- a/src/lexer.rs",
  "+++ b/src/lexer.rs",
  "@@ -3,3 +3,4 @@",
  " fn skip(ch: char) -> bool {",
  "-    ch == ' '",
  "+    ch == ' ' || ch == '\\t'",
  " }",
  "+",
  "@@ -20,2 +20,2 @@ fn read_word(input: &str) -> &str {",
  "-    let end = input.len();",
  "+    let end = input.trim_end().len();",
  "     &input[..end]",
  "",
].join("\n")
const newFilePatch = ["--- /dev/null", "+++ b/docs/notes.txt", "@@ -0,0 +1,3 @@", "+first line", "+second line", "+third line", ""].join("\n")
const deletedFilePatch = ["--- a/old/legacy.txt", "+++ /dev/null", "@@ -1,2 +0,0 @@", "-old line one", "-old line two", ""].join("\n")
const longLine =
  'const LABEL: &str = "a very long label that keeps going well past the end of an eighty column terminal, past one hundred and sixty columns too, so that the diff has to cope with a line wider than the whole screen without breaking the layout";'
const longLinePatch = ["--- a/src/config.rs", "+++ b/src/config.rs", "@@ -1,2 +1,2 @@", '-const LABEL: &str = "short";', `+${longLine}`, " }", ""].join("\n")

const editFile = (file: string, patch: string, status: "modified" | "added" | "deleted", additions: number, deletions: number) => ({
  type: status === "added" ? "add" : status === "deleted" ? "delete" : "update",
  status,
  file,
  filePath: file,
  patch,
  additions,
  deletions,
})

const scenarios: Scenario[] = [
  {
    name: "permission-shell",
    marker: "Permission required",
    entries: [
      { user: "Run the parser tests." },
      assistant(4000, [
        { text: "I will run the parser tests now." },
        {
          tool: "shell",
          status: "running",
          input: { command: "cargo test -p parser" },
          metadata: {},
          permission: { action: "shell", resources: ["cargo test -p parser"] },
        },
      ]),
    ],
  },
  {
    name: "permission-edit",
    marker: "Permission required",
    entries: [
      { user: "Trim the tokens in the parser." },
      assistant(3000, [
        { text: "I will change the parser now." },
        {
          tool: "edit",
          status: "running",
          input: { path: "src/parser.rs" },
          metadata: {},
          permission: {
            action: "edit",
            resources: ["src/parser.rs"],
            metadata: {
              files: [editFile("src/parser.rs", "--- a/src/parser.rs\n+++ b/src/parser.rs\n@@ -10,3 +10,4 @@\n fn parse(token: &str) -> Node {\n-    Node::new(token)\n+    let trimmed = token.trim();\n+    Node::new(trimmed)\n }\n", "modified", 2, 1)],
            },
          },
        },
      ]),
    ],
  },
  {
    name: "tool-states",
    marker: "Checks done.",
    entries: [
      { user: "Check the parser, then run the tests." },
      assistant(9000, [
        { tool: "shell", status: "running", input: { command: "cargo test -p parser" }, metadata: {} },
        { tool: "read", status: "running", input: { path: "src/parser.rs" }, metadata: {} },
        { tool: "grep", status: "running", input: { pattern: "parse_token", path: "src" }, metadata: {} },
        { tool: "edit", status: "running", input: { path: "src/lexer.rs" }, metadata: {} },
        { tool: "shell", status: "error", error: "exit code 2", input: { command: "make docs" }, output: "make: *** no rule to make target docs.", metadata: {} },
        { tool: "read", status: "error", error: "file not found: src/missing.rs", input: { path: "src/missing.rs" }, metadata: {} },
        { tool: "edit", status: "error", error: "patch does not apply to src/lexer.rs", input: { path: "src/lexer.rs" }, metadata: {} },
        { text: "Checks done." },
      ]),
    ],
  },
  {
    name: "collapsed",
    marker: "run-report --all",
    entries: [
      { user: "Run the report." },
      assistant(6000, [
        { tool: "shell", status: "completed", input: { command: "run-report --all" }, output: reportOutput, metadata: {} },
        { text: "The report ran." },
      ]),
    ],
  },
  {
    name: "diff-cases",
    marker: "",
    entries: [],
  },
  {
    name: "errors",
    marker: "Reading the log",
    entries: [
      { user: "Deploy the preview." },
      assistant(2000, [{ text: "Starting the deploy." }], { type: "provider.error", message: "The model server returned 503. Try again later." }),
      { user: "Summarise the log." },
      assistant(1500, [{ text: "Reading the log now." }], { type: "session.interrupted", message: "Step interrupted" }),
    ],
  },
]

// The four diff cases, one edit each, so every case fits the screen on its own.
const diffVariants: Record<string, { file: string; patch: string; status: "modified" | "added" | "deleted"; add: number; del: number }> = {
  a: { file: "src/lexer.rs", patch: lexerPatch, status: "modified", add: 3, del: 2 },
  b: { file: "docs/notes.txt", patch: newFilePatch, status: "added", add: 3, del: 0 },
  c: { file: "old/legacy.txt", patch: deletedFilePatch, status: "deleted", add: 0, del: 2 },
  d: { file: "src/config.rs", patch: longLinePatch, status: "modified", add: 1, del: 1 },
}

function diffEntries(variant: string): Entry[] {
  const item = diffVariants[variant]!
  return [
    { user: "Change the file." },
    assistant(2500, [
      { text: "Here is the change." },
      {
        tool: "edit",
        status: "completed",
        input: { path: item.file },
        output: "",
        metadata: { files: [editFile(item.file, item.patch, item.status, item.add, item.del)] },
      },
    ]),
  ]
}

const scenarioFor = (name: string, variant?: string): Scenario => {
  const found = scenarios.find((scenario) => scenario.name === name)!
  if (name !== "diff-cases") return found
  return { ...found, marker: diffVariants[variant!]!.file, entries: diffEntries(variant!) }
}

const cases: Case[] = [
  { scenario: "permission-shell", width: 80, height: 30, position: "bottom" },
  { scenario: "permission-edit", width: 80, height: 30, position: "bottom" },
  { scenario: "tool-states", width: 80, height: 30, position: "bottom" },
  // The turn is taller than the screen, so the running calls only show when the transcript is scrolled up.
  { scenario: "tool-states", width: 80, height: 30, position: "top" },
  { scenario: "collapsed", width: 80, height: 30, position: "collapsed" },
  { scenario: "collapsed", width: 80, height: 30, position: "expanded" },
  ...["a", "b", "c", "d"].flatMap((variant) =>
    [80, 160].map((width) => ({ scenario: "diff-cases", variant, width, height: 60, position: "bottom" as const })),
  ),
  { scenario: "errors", width: 80, height: 30, position: "bottom" },
]

// Messages in the order the server lists them, newest first, with the permissions it holds.
function serverData(entries: Entry[]) {
  const messages: SessionMessageInfo[] = []
  const permissions: PermissionRequest[] = []
  let clock = 0
  entries.forEach((entry, index) => {
    if ("user" in entry) {
      messages.push({ type: "user", id: `user-${index}`, text: entry.user, time: { created: clock } } as SessionMessageInfo)
      return
    }
    const turn = entry.assistant
    const created = clock
    const messageID = `assistant-${index}`
    const content = turn.parts.map((part, partIndex) => {
      const id = `part-${index}-${partIndex}`
      if ("text" in part) return { type: "text", id, text: part.text }
      if (part.permission) {
        permissions.push({
          id: `per_${index}_${partIndex}`,
          sessionID: SESSION_ID,
          action: part.permission.action,
          resources: part.permission.resources,
          ...(part.permission.metadata ? { metadata: part.permission.metadata } : {}),
          source: { type: "tool", messageID, id },
        } as PermissionRequest)
      }
      // A call that still runs has no completion time.
      const time = part.status === "running" ? { created } : { created, completed: created + 1 }
      return { type: "tool", id, name: part.tool, time, state: toolState(part) }
    })
    clock += turn.duration_ms
    messages.push({
      type: "assistant",
      id: messageID,
      agent: turn.agent,
      model: { providerID: "fixture", id: "fixture" },
      finish: turn.error ? "error" : "stop",
      ...(turn.error ? { error: turn.error } : {}),
      time: { created, completed: clock },
      content,
    } as unknown as SessionMessageInfo)
    clock += 1000
  })
  return { messages, permissions }
}

function toolState(part: Extract<Part, { tool: string }>) {
  const output = part.output ? [{ type: "text", text: part.output }] : []
  if (part.status === "running") return { status: "running", input: part.input, metadata: part.metadata ?? {} }
  if (part.status === "error")
    return { status: "error", error: { type: "tool.error", message: part.error ?? "" }, input: part.input, content: output, metadata: part.metadata ?? {} }
  return { status: "completed", input: part.input, content: output, metadata: part.metadata ?? {} }
}

// The transcript's scroll box, the same search as make_colors.ts.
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

// Every row of the screen with its colours. A run of blanks at the end of a row, with the colour of the row's
// last cell, is dropped, as make.ts trims text.
function screenRows(setup: TestRendererSetup, height: number) {
  const lines = setup.captureSpans().lines
  const chars = setup.captureCharFrame().split("\n")
  return Array.from({ length: height }, (_, row) => {
    const cells = cellsOf(lines[row])
    const text = cells.map((cell) => cell.ch).join("").trimEnd()
    const expected = Array.from(chars[row] ?? "").join("").trimEnd()
    if (text !== expected) throw new Error(`Colour text differs from the character frame on row ${row}`)
    const tail = cells.at(-1)?.bg
    while (cells.length > 0) {
      const last = cells.at(-1)!
      if (last.ch !== " " || last.bg !== tail || last.attributes !== 0) break
      cells.pop()
    }
    return mergeCells(cells)
  })
}

// The screen is final once every row and colour stays the same for a quiet spell of renders. Markdown and
// code are highlighted by a worker after the frame that shows them, so one repeat is not enough.
const QUIET_RENDERS = 8
const MAX_RENDERS = 120

async function settledScreen(setup: TestRendererSetup, height: number, marker: string) {
  const visible = (frame: string) => frame.includes(marker)
  await waitForHighlightedFrame(setup, visible)
  let previous = JSON.stringify(screenRows(setup, height))
  let quiet = 0
  for (let round = 0; round < MAX_RENDERS; round++) {
    await Bun.sleep(150)
    await setup.renderOnce()
    await waitForHighlightedFrame(setup, visible)
    const current = screenRows(setup, height)
    const serialised = JSON.stringify(current)
    quiet = serialised === previous ? quiet + 1 : 0
    previous = serialised
    if (quiet >= QUIET_RENDERS) return current
  }
  throw new Error("Screen did not settle")
}

// The row and column of the first occurrence of the text on the screen, for a mouse click.
function locate(setup: TestRendererSetup, text: string) {
  const lines = setup.captureCharFrame().split("\n")
  const row = lines.findIndex((line) => line.includes(text))
  if (row < 0) throw new Error(`Missing ${text}`)
  return { x: Array.from(lines[row]!.slice(0, lines[row]!.indexOf(text))).length + 2, y: row }
}

async function renderCase(item: Case) {
  const scenario = scenarioFor(item.scenario, item.variant)
  const { messages, permissions } = serverData(scenario.entries)
  const session = {
    id: SESSION_ID,
    title: "View states",
    projectID: "proj_view",
    location: { directory },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    time: { created: 0, updated: 0 },
  }
  const served = { messages: messages.toReversed(), permissions }
  await using state = await tmpdir()
  const setup = await createTestRenderer({ width: item.width, height: item.height, kittyKeyboard: true })
  await setup.renderer.setupTerminal()
  setup.renderer.start()
  const calls = createFetch((url) => {
    if (url.pathname === "/api/session") return json({ data: [session], cursor: {} })
    if (url.pathname === `/api/session/${SESSION_ID}`) return json({ data: session })
    if (url.pathname === `/api/session/${SESSION_ID}/message`) return json({ data: served.messages, cursor: {} })
    if (url.pathname === `/api/session/${SESSION_ID}/permission`) return json({ data: served.permissions, cursor: {} })
    if (url.pathname === `/api/session/${SESSION_ID}/inbox`) return json({ data: [] })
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
    const marker = item.marker ?? scenario.marker
    let screen = await settledScreen(setup, item.height, marker)
    if (item.position === "top") {
      const scroll = transcriptScroll(setup)
      for (let tick = 0; tick < 600 && scroll.scrollTop > 0; tick++) {
        await setup.mockMouse.scroll(scroll.viewport.x + 2, scroll.viewport.y + 2, "up")
        await setup.renderOnce()
      }
      await setup.mockMouse.moveTo(0, 0)
      await setup.renderOnce()
      screen = await settledScreen(setup, item.height, "cargo test -p parser")
    }
    if (item.position === "expanded") {
      const target = locate(setup, "run-report --all")
      await setup.mockMouse.click(target.x, target.y)
      await setup.renderOnce()
      // The pointer must not rest on the block, which would draw its hover colour.
      await setup.mockMouse.moveTo(0, 0)
      await setup.renderOnce()
      screen = await settledScreen(setup, item.height, "report line 40 ok")
    }
    return { screen, served }
  } finally {
    setup.renderer.destroy()
    await task
    await server.stop()
  }
}

test("writes the whole-screen states of the session", async () => {
  const lines: string[] = []
  for (const item of cases) {
    const { screen, served } = await renderCase(item)
    const record = {
      scenario: item.scenario,
      ...(item.variant ? { variant: item.variant } : {}),
      width: item.width,
      height: item.height,
      position: item.position,
      server: served,
      rows: screen,
    }
    lines.push(JSON.stringify(record))
  }
  writeFileSync(outPath, `{"cases":[\n${lines.join(",\n")}\n]}\n`)
  expect(lines.length).toBe(cases.length)
}, 900_000)
