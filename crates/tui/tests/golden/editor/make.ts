// Generator for the editor goldens: sequences.json.gz (text, cursor and selection after each step)
// and history.json (JSONL parsing, dedupe and limits of the prompt history and stash).
// Run from crates/tui with bun. It drives the real OpenTUI TextareaRenderable headless, with
// the key handler the prompt uses, and calls the real TypeScript pure functions from
// packages/tui. The only part copied is the paste rule of component/prompt/index.tsx
// (CRLF, trim, line count, summary), because that code lives inside the Solid component.
// Inputs are made-up text. The output is written next to this file.
// Run it from packages/tui so the Solid preload applies to the TypeScript sources:
//   bun --preload @opentui/solid/preload ../../crates/tui/tests/golden/editor/make.ts
// It writes sequences.json.gz and history.json next to this file and nothing under packages/.

import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"

const ROOT = join(import.meta.dir, "..", "..", "..", "..", "..")
const TUI = join(ROOT, "packages", "tui")
const CORE = join(TUI, "node_modules", "@opentui", "core")
const OUT = import.meta.dir

const { createTestRenderer } = await import(join(CORE, "testing.js"))
const { TextareaRenderable } = await import(join(CORE, "index.bun.js"))
const { expandTrackedPastedText } = await import(join(TUI, "src", "prompt", "part.ts"))
const history = await import(join(TUI, "src", "prompt", "history.tsx"))
const stash = await import(join(TUI, "src", "prompt", "stash.tsx"))

type Step =
  | { op: "command"; name: string }
  | { op: "type"; text: string }
  | { op: "paste"; text: string }
  | { op: "wrap"; width: number }
  | { op: "delete_selection" }

// The key each input command is bound to in the default table (src/keys/defaults.json).
type KeyEvent = { name: string; sequence: string; ctrl?: boolean; meta?: boolean; shift?: boolean; super?: boolean }
const COMMAND_KEYS: Record<string, KeyEvent> = {
  "input.submit": { name: "return", sequence: "\r" },
  "input.newline": { name: "return", sequence: "\r" },
  "input.move.left": { name: "left", sequence: "" },
  "input.move.right": { name: "right", sequence: "" },
  "input.move.up": { name: "up", sequence: "" },
  "input.move.down": { name: "down", sequence: "" },
  "input.select.left": { name: "left", sequence: "", shift: true },
  "input.select.right": { name: "right", sequence: "", shift: true },
  "input.select.up": { name: "up", sequence: "", shift: true },
  "input.select.down": { name: "down", sequence: "", shift: true },
  "input.line.home": { name: "a", sequence: "", ctrl: true },
  "input.line.end": { name: "e", sequence: "", ctrl: true },
  "input.select.line.home": { name: "a", sequence: "", ctrl: true, shift: true },
  "input.select.line.end": { name: "e", sequence: "", ctrl: true, shift: true },
  "input.visual.line.home": { name: "a", sequence: "", meta: true },
  "input.visual.line.end": { name: "e", sequence: "", meta: true },
  "input.select.visual.line.home": { name: "a", sequence: "", meta: true, shift: true },
  "input.select.visual.line.end": { name: "e", sequence: "", meta: true, shift: true },
  "input.buffer.home": { name: "home", sequence: "" },
  "input.buffer.end": { name: "end", sequence: "" },
  "input.select.buffer.home": { name: "home", sequence: "", shift: true },
  "input.select.buffer.end": { name: "end", sequence: "", shift: true },
  "input.delete.line": { name: "d", sequence: "", ctrl: true, shift: true },
  "input.delete.to.line.end": { name: "k", sequence: "", ctrl: true },
  "input.delete.to.line.start": { name: "u", sequence: "", ctrl: true },
  "input.backspace": { name: "backspace", sequence: "" },
  "input.delete": { name: "delete", sequence: "" },
  "input.undo": { name: "-", sequence: "", ctrl: true },
  "input.redo": { name: ".", sequence: "", ctrl: true },
  "input.word.forward": { name: "f", sequence: "", meta: true },
  "input.word.backward": { name: "b", sequence: "", meta: true },
  "input.select.word.forward": { name: "f", sequence: "", meta: true, shift: true },
  "input.select.word.backward": { name: "b", sequence: "", meta: true, shift: true },
  "input.delete.word.forward": { name: "d", sequence: "", meta: true },
  "input.delete.word.backward": { name: "w", sequence: "", ctrl: true },
  "input.select.all": { name: "a", sequence: "", super: true },
}

const COMMANDS = Object.keys(COMMAND_KEYS)

// Typed characters: single keys and whole graphemes, including CJK, emoji, flags and combining marks.
const TYPED = ["a", "b", "c", "x", " ", "é", "e\u0301", "你", "好", "😀", "👍🏽", "🇯🇵", "👩‍💻", "1", "-", "."]
const PASTES = ["one\ntwo\nthree", "short", "a\r\nb\r\nc", "line\n".repeat(3), "x".repeat(160), "你好\n世界\n😀"]

function prng(seed: number) {
  let state = seed >>> 0
  return () => {
    state = (state + 0x6d2b79f5) >>> 0
    let value = state
    value = Math.imul(value ^ (value >>> 15), value | 1)
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61)
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296
  }
}

const setup = await createTestRenderer({ width: 80, height: 24 })
const renderer = setup.renderer
const widthMethod = renderer.widthMethod

const SUMMARY_THRESHOLD = 150
const PASTE_TYPE = "prompt-part"

// Byte offset in the UTF-8 text for a cell offset (one cell per newline), as the editor reports them.
function byteAt(text: string, cells: number, buffer: any) {
  const index = buffer.cellOffsetToStringIndex(cells)
  return Buffer.byteLength(text.slice(0, index), "utf8")
}

function pressKey(textarea: any, key: KeyEvent) {
  textarea.handleKeyPress({
    name: key.name,
    sequence: key.sequence,
    ctrl: !!key.ctrl,
    meta: !!key.meta,
    shift: !!key.shift,
    super: !!key.super,
    hyper: false,
  })
}

function runStep(textarea: any, step: Step, state: { typeId: number }) {
  if (step.op === "delete_selection") {
    textarea.deleteSelectedText()
    return
  }
  if (step.op === "wrap") {
    textarea.editorView.setViewportSize(step.width, 5)
    textarea.width = step.width
    return
  }
  if (step.op === "type") {
    for (const grapheme of Array.from(new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(step.text), (s: any) => s.segment)) {
      pressKey(textarea, { name: grapheme.length === 1 ? grapheme : grapheme, sequence: grapheme })
    }
    return
  }
  if (step.op === "paste") return pasteLikeComponent(textarea, step.text, state)
  // The prompt intercepts Return before the textarea sees it, so the textarea does not change.
  if (step.name === "input.submit") return
  const key = COMMAND_KEYS[step.name]
  if (!key) throw new Error(`unknown command ${step.name}`)
  pressKey(textarea, key)
}

// The paste rule of component/prompt/index.tsx: CRLF to LF, trim for the count, a summary for three lines or
// more, or more than 150 characters; a repeat of the same summary right after it expands it.
function pasteLikeComponent(textarea: any, raw: string, state: { typeId: number }) {
  const normalized = raw.replace(/\r\n?/g, "\n")
  const content = normalized.trim()
  const lines = (content.match(/\n/g)?.length ?? 0) + 1
  if (!(lines >= 3 || content.length > SUMMARY_THRESHOLD)) {
    textarea.insertText(normalized)
    return
  }
  const cursor = textarea.cursorOffset
  const previous = textarea.extmarks
    .getAllForTypeId(state.typeId)
    .find((mark: any) => (mark.end === cursor || mark.end + 1 === cursor) && mark.data?.pasted === content)
  if (previous) {
    textarea.setSelection(previous.start, previous.end)
    textarea.insertText(content)
    return
  }
  const label = `[Pasted ~${lines} lines]`
  const start = cursor
  const end = start + textarea.editBuffer.measureText(label)
  textarea.insertText(label + " ")
  textarea.extmarks.create({ start, end, virtual: true, typeId: state.typeId, data: { pasted: content, label } })
}

// A selection whose two ends fall on the same byte is no selection.
function selectionBytes(text: string, buffer: any, selection: { start: number; end: number } | null) {
  if (!selection) return null
  const start = byteAt(text, selection.start, buffer)
  const end = byteAt(text, selection.end, buffer)
  return start === end ? null : [start, end]
}

function snapshot(textarea: any) {
  const text: string = textarea.plainText
  const buffer = textarea.editBuffer
  const selection = textarea.getSelection()
  const pasted = textarea.extmarks
    .getAllForTypeId(snapshotTypeId)
    .map((mark: any) => ({
      start: byteAt(text, mark.start, buffer),
      end: byteAt(text, mark.end, buffer),
      label: mark.data?.label,
      text: mark.data?.pasted,
    }))
    .sort((a: any, b: any) => a.start - b.start)
  return {
    text,
    cursor: byteAt(text, textarea.cursorOffset, buffer),
    selection: selectionBytes(text, buffer, selection),
    pasted,
  }
}

let snapshotTypeId = 0

// A typed newline is the Return key, which the prompt binds to input.newline, so it is written as that command.
function expandNewlines(steps: Step[]): Step[] {
  return steps.flatMap((step): Step[] => {
    if (step.op !== "type" || !step.text.includes("\n")) return [step]
    return step.text.split("\n").flatMap((part, index) => [
      ...(index > 0 ? [{ op: "command", name: "input.newline" } as Step] : []),
      ...(part ? [{ op: "type", text: part } as Step] : []),
    ])
  })
}

// The app renders between key presses, and OpenTUI keeps its view cursor (used for selections)
// up to date only when it renders. So every step is followed by a render.
async function runCase(name: string, rawSteps: Step[], wrapMode: "char" | "word" = "char") {
  const steps = expandNewlines(rawSteps)
  const textarea: any = new TextareaRenderable(renderer, { width: 40, height: 5, wrapMode })
  renderer.root.add(textarea)
  textarea.focus()
  const state = { typeId: textarea.extmarks.registerType(PASTE_TYPE) }
  snapshotTypeId = state.typeId
  const trace = []
  for (const step of steps) {
    runStep(textarea, step, state)
    await setup.renderOnce()
    trace.push(snapshot(textarea))
  }
  const parts = textarea.extmarks
    .getAllForTypeId(state.typeId)
    .map((mark: any) => ({ source: { start: mark.start, end: mark.end, text: mark.data?.label }, text: mark.data?.pasted }))
  const expanded = expandTrackedPastedText(
    textarea.plainText,
    parts.map((part: any) => ({ start: part.source.start, end: part.source.end, text: part.text })),
    widthMethod,
  )
  textarea.destroy?.()
  return { name, wrapMode, steps, trace, expanded }
}

// Hand-written cases first. Each one is a named situation the editor must handle.
const hand: [string, Step[]][] = [
  ["typed ascii then left and insert", [
    { op: "type", text: "abc" }, { op: "command", name: "input.move.left" }, { op: "type", text: "x" }]],
  ["undo steps are one per typed key", [
    { op: "type", text: "hello" }, { op: "command", name: "input.undo" }, { op: "command", name: "input.undo" }]],
  ["redo after undo", [
    { op: "type", text: "ab" }, { op: "command", name: "input.undo" }, { op: "command", name: "input.redo" }, { op: "command", name: "input.redo" }]],
  ["new edit clears redo", [
    { op: "type", text: "ab" }, { op: "command", name: "input.undo" }, { op: "type", text: "z" }, { op: "command", name: "input.redo" }]],
  ["backspace then undo", [
    { op: "type", text: "ab" }, { op: "command", name: "input.backspace" }, { op: "command", name: "input.undo" }]],
  ["delete word backward is one undo step", [
    { op: "type", text: "hello world" }, { op: "command", name: "input.delete.word.backward" }, { op: "command", name: "input.undo" }]],
  ["kill to line start at the end", [
    { op: "type", text: "ab cd" }, { op: "command", name: "input.delete.to.line.start" }, { op: "command", name: "input.undo" }]],
  ["kill to line end at the start", [
    { op: "type", text: "abc" }, { op: "command", name: "input.line.home" }, { op: "command", name: "input.delete.to.line.end" }, { op: "command", name: "input.undo" }]],
  ["delete line", [
    { op: "type", text: "abc" }, { op: "command", name: "input.delete.line" }, { op: "command", name: "input.undo" }]],
  ["newline splits and undo", [
    { op: "type", text: "ab" }, { op: "command", name: "input.newline" }, { op: "type", text: "cd" }, { op: "command", name: "input.undo" }]],
  ["shift left selects, backspace (OpenTUI ignores the selection)", [
    { op: "type", text: "abcd" }, { op: "command", name: "input.select.left" }, { op: "command", name: "input.select.left" }, { op: "command", name: "input.backspace" }]],
  ["shift left selects, typing (OpenTUI does not replace it)", [
    { op: "type", text: "abc" }, { op: "command", name: "input.select.left" }, { op: "command", name: "input.select.left" }, { op: "type", text: "x" }]],
  ["select all", [
    { op: "type", text: "ab" }, { op: "command", name: "input.select.all" }]],
  ["CJK cursor and backspace", [
    { op: "type", text: "你好" }, { op: "command", name: "input.move.left" }, { op: "command", name: "input.backspace" }]],
  ["emoji with skin tone, left and backspace", [
    { op: "type", text: "😀👍🏽x" }, { op: "command", name: "input.move.left" }, { op: "command", name: "input.backspace" }]],
  ["flag and ZWJ family", [
    { op: "type", text: "🇯🇵👩‍💻" }, { op: "command", name: "input.move.left" }, { op: "command", name: "input.move.left" }, { op: "command", name: "input.delete" }]],
  ["combining mark moves as one", [
    { op: "type", text: "e\u0301x" }, { op: "command", name: "input.move.left" }, { op: "command", name: "input.move.left" }]],
  ["word movement over mixed scripts", [
    { op: "type", text: "hello 你好 world" }, { op: "command", name: "input.word.backward" }, { op: "command", name: "input.word.backward" }, { op: "command", name: "input.word.forward" }]],
  ["delete word forward", [
    { op: "type", text: "one two" }, { op: "command", name: "input.buffer.home" }, { op: "command", name: "input.delete.word.forward" }]],
  ["buffer home and end", [
    { op: "type", text: "a\nb\nc" }, { op: "command", name: "input.buffer.home" }, { op: "command", name: "input.buffer.end" }]],
  ["line home and end on second line", [
    { op: "type", text: "first\nsecond" }, { op: "command", name: "input.line.home" }, { op: "command", name: "input.move.up" }, { op: "command", name: "input.line.end" }]],
  ["up and down keep the column", [
    { op: "type", text: "abcdef\nxy\nabcdef" }, { op: "command", name: "input.move.up" }, { op: "command", name: "input.move.up" }, { op: "command", name: "input.move.down" }]],
  ["visual line with soft wrap", [
    { op: "wrap", width: 10 }, { op: "type", text: "abcdefghijklmnopqrstuvwxyz" },
    { op: "command", name: "input.visual.line.home" }, { op: "command", name: "input.visual.line.home" }, { op: "command", name: "input.visual.line.end" }]],
  ["visual line selection with soft wrap", [
    { op: "wrap", width: 10 }, { op: "type", text: "abcdefghijklmnopqrstuvwxyz" },
    { op: "command", name: "input.select.visual.line.home" }]],
  ["select then move keeps selection", [
    { op: "type", text: "abcdef" }, { op: "command", name: "input.select.left" }, { op: "command", name: "input.select.left" }, { op: "command", name: "input.move.left" }]],
  ["paste short", [{ op: "paste", text: "short" }]],
  ["paste CRLF normalised", [{ op: "paste", text: "a\r\nb\r\nc" }]],
  ["paste three lines becomes a summary, then expands on repeat", [
    { op: "paste", text: "one\ntwo\nthree" }, { op: "paste", text: "one\ntwo\nthree" }]],
  ["paste long single line becomes a summary", [{ op: "type", text: "> " }, { op: "paste", text: "x".repeat(160) }, { op: "type", text: "!" }]],
  ["typing after a summary and undo", [
    { op: "paste", text: "a\nb\nc" }, { op: "type", text: "z" }, { op: "command", name: "input.undo" }]],
  ["backspace into a summary removes it", [
    { op: "paste", text: "a\nb\nc" }, { op: "command", name: "input.backspace" }, { op: "command", name: "input.backspace" }]],
  ["pasted tab takes two cells", [{ op: "paste", text: "a\tb" }, { op: "command", name: "input.move.left" }]],
  ["delete selection after shift left", [
    { op: "type", text: "abcd" }, { op: "command", name: "input.select.left" }, { op: "delete_selection" }, { op: "command", name: "input.undo" }]],
  ["unicode and undo to empty", [
    { op: "type", text: "你" }, { op: "type", text: "😀" }, { op: "command", name: "input.undo" }, { op: "command", name: "input.undo" }, { op: "command", name: "input.undo" }]],
]

// Random sequences: a fixed seed, so the same steps come out each time.
function randomCase(index: number): [string, Step[]] {
  const next = prng(1000 + index)
  const length = 5 + Math.floor(next() * 25)
  const steps: Step[] = []
  if (next() < 0.2) steps.push({ op: "wrap", width: 6 + Math.floor(next() * 10) })
  for (let i = 0; i < length; i++) {
    const roll = next()
    if (roll < 0.35) steps.push({ op: "type", text: TYPED[Math.floor(next() * TYPED.length)]! })
    else if (roll < 0.4) steps.push({ op: "paste", text: PASTES[Math.floor(next() * PASTES.length)]! })
    else steps.push({ op: "command", name: COMMANDS[Math.floor(next() * COMMANDS.length)]! })
  }
  return [`random ${index}`, steps]
}

const cases = []
for (const [name, steps] of hand) cases.push(await runCase(name, steps))
for (let index = 0; index < 300; index++) {
  const [name, steps] = randomCase(index)
  cases.push(await runCase(name, steps))
}

// The prompt wraps by word (the textarea's default), so these type whole words into narrow boxes.
const WORDS = ["alpha ", "be", " ", "  ", "gamma-delta", "a.b", "(x) ", "hello, ", "end.", "你好世界", "かな", "abc你", "😀 ", "longunbrokenword", "_x$", "don't ", "\n", "\t"]
function wordCase(index: number): [string, Step[]] {
  const next = prng(5000 + index)
  const length = 6 + Math.floor(next() * 20)
  const steps: Step[] = [{ op: "wrap", width: 5 + Math.floor(next() * 12) }]
  for (let i = 0; i < length; i++) {
    const roll = next()
    if (roll < 0.45) steps.push({ op: "type", text: WORDS[Math.floor(next() * WORDS.length)]! })
    else if (roll < 0.48) steps.push({ op: "paste", text: PASTES[Math.floor(next() * PASTES.length)]! })
    else steps.push({ op: "command", name: COMMANDS[Math.floor(next() * COMMANDS.length)]! })
  }
  return [`words ${index}`, steps]
}
for (let index = 0; index < 250; index++) {
  const [name, steps] = wordCase(index)
  cases.push(await runCase(name, steps, "word"))
}

mkdirSync(OUT, { recursive: true })
// One case on a line and empty lists left out, so the file stays small.
const lines = cases.map((item) =>
  JSON.stringify(item, (key, value) => (key === "pasted" && Array.isArray(value) && value.length === 0 ? undefined : value)),
)
writeFileSync(join(OUT, "sequences.json.gz"), Bun.gzipSync(`{"widthMethod":${JSON.stringify(widthMethod)},"cases":[\n${lines.join(",\n")}\n]}\n`, { level: 9 }))

// History and stash: the pure TypeScript functions, fed with made-up lines.
const historyLines = [
  JSON.stringify({ text: "first", pasted: [] }),
  "not json",
  "",
  JSON.stringify({ text: "second", pasted: [], mode: "shell" }),
  JSON.stringify({ text: 3, pasted: [] }),
  JSON.stringify({ text: "third", pasted: [], files: [{ uri: "file:///tmp/a.png", mime: "image/png" }] }),
  JSON.stringify([1, 2]),
  JSON.stringify({ text: "fourth", pasted: [{ text: "pasted", source: { start: 0, end: 6, text: "[Pasted ~3 lines]" } }] }),
]
const manyLines = Array.from({ length: 60 }, (_, i) => JSON.stringify({ text: `entry ${i}`, pasted: [] })).join("\n")

const stashLines = [
  JSON.stringify({ prompt: { text: "stash one", pasted: [] }, timestamp: 1 }),
  JSON.stringify({ prompt: { text: "no timestamp", pasted: [] } }),
  JSON.stringify({ prompt: { text: 5, pasted: [] }, timestamp: 2 }),
  "{broken",
  JSON.stringify({ prompt: { text: "stash two", pasted: [], mode: "normal" }, timestamp: 3 }),
]
const manyStash = Array.from({ length: 55 }, (_, i) => JSON.stringify({ prompt: { text: `s${i}`, pasted: [] }, timestamp: i })).join("\n")

const { isDuplicateEntry, parsePromptHistory, parsePromptInfo, MAX_HISTORY_ENTRIES } = history
const { parsePromptStash, MAX_STASH_ENTRIES } = stash
const historyCases = [
  { name: "mixed lines", input: historyLines.join("\n") + "\n", parsed: parsePromptHistory(historyLines.join("\n") + "\n") },
  { name: "sixty entries keep the last fifty", input: manyLines + "\n", parsed: parsePromptHistory(manyLines + "\n") },
  { name: "empty", input: "", parsed: parsePromptHistory("") },
]
const stashCases = [
  { name: "mixed lines", input: stashLines.join("\n") + "\n", parsed: parsePromptStash(stashLines.join("\n") + "\n") },
  { name: "fifty-five entries keep the last fifty", input: manyStash + "\n", parsed: parsePromptStash(manyStash + "\n") },
]
const dedupe = [
  { a: { text: "x", pasted: [] }, b: { text: "x", pasted: [] } },
  { a: { text: "x", pasted: [] }, b: { pasted: [], text: "x" } },
  { a: { text: "x", pasted: [] }, b: { text: "y", pasted: [] } },
  { a: undefined, b: { text: "x", pasted: [] } },
].map((item) => ({ ...item, duplicate: isDuplicateEntry(item.a, item.b) }))
const info = [
  { text: "x", pasted: [] },
  { text: "x" },
  { text: "x", pasted: [], files: [{ uri: "file:///tmp/a.png", mime: "image/png" }] },
  { text: "x", pasted: [], files: [{ uri: "https://example.test/a.png", mime: "image/png" }] },
  null,
  "text",
].map((value) => ({ value, parsed: parsePromptInfo(value) }))

const { measureEditText } = await import(join(CORE, "index.bun.js"))
const { appendPrompt, removePrompt } = history
const { promptOffsetIndex } = await import(join(TUI, "src", "prompt", "display.ts"))
const attachment = await import(join(TUI, "src", "prompt", "attachment.ts"))
const { normalizePromptContent } = await import(join(TUI, "src", "prompt", "content.ts"))

// UTF-16 positions are turned into byte positions, which the Rust editor uses.
const bytes = (text: string, index: number) => Buffer.byteLength(text.slice(0, index), "utf8")
const prompt = (text: string, chips: [string, "pasted" | "files" | "agents"][] = []) => {
  const out: any = { text, files: [], agents: [], skills: [], pasted: [] }
  for (const [label, kind] of chips) {
    const index = text.indexOf(label)
    const start = measureEditText(text.slice(0, index), { widthMethod })
    const range = { start, end: start + measureEditText(label, { widthMethod }), text: label }
    if (kind === "pasted") out.pasted.push({ text: "body of " + label, source: range })
    else out[kind].push({ uri: "file:///tmp/made-up", name: label, mention: range })
  }
  return out
}
const prompts = [
  prompt(""),
  prompt("plain"),
  prompt("ask @a.ts now", [["@a.ts", "files"]]),
  prompt("你好 [Pasted ~3 lines] 😀", [["[Pasted ~3 lines]", "pasted"]]),
  prompt("e\u0301 @agent\nsecond", [["@agent", "agents"]]),
  prompt("line\n", []),
]
const joins = []
const removals = []
for (const first of prompts) {
  for (const second of prompts) {
    const joined = appendPrompt(first, second, widthMethod)
    joins.push({ first, second, joined })
    const at = first.text.length ? first.text.length + 2 : 0
    for (const typed of ["", " tail @x", "\n\nmore"]) {
      const current = structuredClone(joined)
      current.text += typed
      if (typed.includes("@x")) {
        const start = measureEditText(current.text.slice(0, current.text.indexOf("@x")), { widthMethod })
        current.files.push({ uri: "file:///tmp/x", mention: { start, end: start + 2, text: "@x" } })
      }
      const removed = removePrompt(current, second, at, widthMethod)
      removals.push({ current, removed: second, at: bytes(current.text, at), result: removed })
    }
    // Taking out the first part leaves the second.
    removals.push({ current: joined, removed: first, at: 0, result: removePrompt(joined, first, 0, widthMethod) })
  }
}
const offsets = ["", "abc", "你好x", "e\u0301😀\nz", "👩‍💻👍🏽"].flatMap((text) =>
  [0, 1, 2, 3, 4, 7, 40].map((offset) => ({ text, offset, index: bytes(text, promptOffsetIndex(text, offset, widthMethod)) })),
)
const png = "data:image/png;base64,AA"
const chip = (uri: string, label: string, name?: string) => ({ uri, name, mention: { start: 0, end: 1, text: label } })
const existing = [chip(png, "[Image 2]", "a"), chip("data:application/pdf;base64,AA", "[PDF 1]"), { uri: png }]
const labels = [
  { uri: png, name: "a" },
  { uri: png, name: "b" },
  { uri: "data:image/jpeg;base64,BB" },
  { uri: "data:application/pdf;base64,CC" },
  { uri: "file:///tmp/clip.MP4" },
  { uri: "data:video/webm;base64,AA" },
].map((file) => ({ files: existing, file, label: attachment.promptAttachmentLabel(existing, file) }))
const repeated = [chip(png, "[Image 1]"), chip(png, "[Image 1]"), chip(png, "[Image 2]"), { uri: png }, { uri: png }]
const images = { files: repeated, kept: attachment.deduplicatePromptImages(repeated) }
const mentioned = [{ uri: "new-1" }]
const keep = { files: repeated.slice(2), mentioned, result: attachment.preserveMentionlessPromptAttachments(repeated.slice(2), mentioned) }
const contents = ["", "a", "a\n", "a\r\n", "a\nb\n", "a\rb\r\n", "\n"].map((value) => ({ value, result: normalizePromptContent(value) }))

writeFileSync(
  join(OUT, "compose.json"),
  JSON.stringify({ joins, removals, offsets, labels, images, keep, contents }) + "\n",
)

writeFileSync(
  join(OUT, "history.json"),
  JSON.stringify(
    {
      maxHistoryEntries: MAX_HISTORY_ENTRIES,
      maxStashEntries: MAX_STASH_ENTRIES,
      history: historyCases,
      stash: stashCases,
      dedupe,
      info,
    },
    null,
    1,
  ) + "\n",
)

renderer.destroy?.()
process.exit(0)
