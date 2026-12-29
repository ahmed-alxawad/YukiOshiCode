// Golden frames for the Rust session view. The real TypeScript session renders each
// made-up scenario from scenarios.json in a test terminal, against a mock server, and the
// message area of the transcript is written to frames.json. tests/view.rs renders the
// same scenarios with ratatui and compares the text row by row.
//
// Run it from packages/tui, with the test preload, after copying this file into
// packages/tui/test/ (the imports are relative to that folder), then delete the copy:
//   VIEW_SCENARIOS=<crate>/tests/golden/view/scenarios.json VIEW_OUT=<folder>/frames.json bun test view-golden.test.tsx
import { expect, test } from "bun:test"
import { readFileSync, writeFileSync } from "node:fs"
import { ScrollBoxRenderable, type Renderable } from "@opentui/core"
import { createTestRenderer, type TestRendererSetup } from "@opentui/core/testing"
import { Effect, FileSystem } from "effect"
import { Global } from "@yukioshi/util/global"
import type { SessionMessageInfo } from "@yukioshi/client"
import { createEventStream, createFetch, directory, json } from "./fixture/tui-client"
import { tmpdir } from "./fixture/fixture"
import { waitForHighlightedFrame } from "./fixture/frame"

const WIDTHS = [40, 60, 80, 100]
const HEIGHT = 30
const SESSION_ID = "ses_view_golden"

type Scenario = { name: string; messages?: Entry[]; generated?: { pairs: number } }
type Entry = { user: string } | { assistant: Assistant }
type Assistant = { agent: string; model: string; duration_ms: number; parts: Part[] }
type Part =
  | { text: string }
  | { tool: string; status: "completed" | "error"; error?: string; input: Record<string, unknown>; output: string; metadata: Record<string, unknown> }

type Case = { scenario: string; width: number; position: "bottom" | "top" }

const scenarios = JSON.parse(readFileSync(process.env.VIEW_SCENARIOS ?? "scenarios.json", "utf8")) as Scenario[]
const outPath = process.env.VIEW_OUT ?? "frames.json"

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

// The rows of the transcript's scroll box, cut to its columns.
function transcriptRows(setup: TestRendererSetup) {
  const find = (node: Renderable): ScrollBoxRenderable | undefined => {
    const own = node instanceof ScrollBoxRenderable && node.viewport.height > 2 ? node : undefined
    const inner = node.getChildren().map((child) => find(child as Renderable)).filter(Boolean)
    const all = [own, ...inner].filter((item): item is ScrollBoxRenderable => item !== undefined)
    return all.sort((a, b) => b.viewport.height - a.viewport.height)[0]
  }
  const scroll = find(setup.renderer.root)
  if (!scroll) throw new Error("Missing transcript")
  const { x, y, width, height } = scroll.viewport
  const frame = setup.captureCharFrame().split("\n")
  const rows = frame.slice(y, y + height).map((line) => Array.from(line).slice(x, x + width).join("").trimEnd())
  return { rows, scroll }
}

async function renderCase(scenario: Scenario, width: number, position: "bottom" | "top") {
  const entries = entriesOf(scenario)
  const messages = serverMessages(entries)
  const session = {
    id: SESSION_ID,
    title: "View golden",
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
    const marker = finalText ? finalText.slice(0, 20) : "Build"
    await waitForHighlightedFrame(setup, (frame) => frame.includes(marker))
    if (position === "top") {
      const { scroll } = transcriptRows(setup)
      for (let tick = 0; tick < 600 && scroll.scrollTop > 0; tick++) {
        await setup.mockMouse.scroll(scroll.viewport.x + 2, scroll.viewport.y + 2, "up")
        await setup.renderOnce()
      }
    }
    const { rows, scroll } = transcriptRows(setup)
    return { rows, scrollHeight: scroll.scrollHeight, viewport: scroll.viewport.height }
  } finally {
    setup.renderer.destroy()
    await task
    await server.stop()
  }
}

const cases: Case[] = []
for (const scenario of scenarios) {
  for (const width of WIDTHS) {
    cases.push({ scenario: scenario.name, width, position: "bottom" })
    if (scenario.name === "long" || scenario.name === "tools") cases.push({ scenario: scenario.name, width, position: "top" })
  }
}

test("writes the session frames of the scenarios", async () => {
  const output: unknown[] = []
  for (const item of cases) {
    const scenario = scenarios.find((candidate) => candidate.name === item.scenario)!
    const frame = await renderCase(scenario, item.width, item.position)
    output.push({ ...item, height: frame.viewport, scrollHeight: frame.scrollHeight, rows: frame.rows })
  }
  writeFileSync(outPath, JSON.stringify({ cases: output }, null, 1) + "\n")
  expect(output.length).toBe(cases.length)
}, 600_000)
