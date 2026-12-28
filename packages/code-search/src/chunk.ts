import path from "node:path"
import { readFile } from "node:fs/promises"
import { Language, Parser, type Node } from "web-tree-sitter"
import { wasmPath } from "./files"
import { grammarForPath, type GrammarSpec } from "./grammars"
import type { Chunk } from "./types"

const TARGET_CHARS = 1000
/** Tolerance of 15 percent over the target, so a split can land on a good boundary. */
const MAX_CHARS = 1150
const MIN_CHUNK_CHARS = 50
/** A split must leave at least this much for the next chunk. */
const MIN_NEXT_CHARS = 200

/** One physical line, or one character piece of a line too long to fit. */
interface Unit {
  text: string
  line: number
  endsLine: boolean
  /** Quality of a split before this unit: 2 declaration, 1 after a blank line, 0 otherwise. */
  rank: number
}

/** Half-open range of units. */
interface Range {
  from: number
  to: number
}

/** Character count of units[from..to), including newlines. */
type Sizer = (from: number, to: number) => number

type Family = "markdown" | "python" | "code" | "plain"

const DECLARATION_PATTERNS: Record<Family, RegExp | undefined> = {
  markdown: /^#{1,6}\s/,
  python: /^(?:@|async\s+def\b|def\b|class\b)/,
  code: /^(?:export\b|(?:pub(?:\([^)]*\))?|public|private|protected|static|abstract|async|final)\s+)*(?:function|class|interface|type|struct|enum|trait|impl|fn|func|def|module|namespace|object)\b/,
  plain: undefined,
}

const MARKDOWN_EXTENSIONS = new Set([".md", ".markdown", ".mdx"])
const PLAIN_EXTENSIONS = new Set([".txt", ".json", ".yaml", ".yml", ".ini", ".xml", ".gradle"])

/** Tells whether the line at a 0-based row starts a declaration. */
type DeclarationTest = (row: number, line: string) => boolean

/**
 * Splits a file into chunks of about 1000 characters, preferring symbol boundaries.
 * Files with a grammar are split at tree-sitter declarations; others use regexes.
 * Throws when a grammar exists but cannot be loaded, rather than guessing.
 */
export async function chunkFile(relPath: string, text: string): Promise<Chunk[]> {
  if (text === "") return []
  const isDeclaration = await declarationTestFor(relPath, text)
  const units = buildUnits(text, isDeclaration)
  const sizeOf = sizer(units)
  const ranges = mergeSmallRanges(planRanges(units, sizeOf), sizeOf)
  return ranges
    .map((range) => renderChunk(relPath, units, range))
    .filter((chunk) => chunk.text.trim() !== "")
}

async function declarationTestFor(relPath: string, text: string): Promise<DeclarationTest> {
  const grammar = grammarForPath(relPath)
  if (grammar !== undefined) {
    const rows = await declarationRows(grammar, text)
    return (row) => rows.has(row)
  }
  const pattern = DECLARATION_PATTERNS[familyFor(relPath)]
  return (_row, line) => pattern !== undefined && pattern.test(line)
}

function familyFor(relPath: string): Family {
  const ext = path.posix.extname(relPath).toLowerCase()
  if (MARKDOWN_EXTENSIONS.has(ext)) return "markdown"
  if (ext === ".py") return "python"
  if (PLAIN_EXTENSIONS.has(ext)) return "plain"
  return "code"
}

function buildUnits(text: string, isDeclaration: DeclarationTest): Unit[] {
  const lines = text.split("\n")
  // A trailing newline must not create an extra, empty line.
  if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop()
  const units: Unit[] = []
  let previous = ""
  lines.forEach((line, index) => {
    const rank = boundaryRank(index, line, previous, isDeclaration)
    splitLongLine(line).forEach((piece, pieceIndex) => {
      // Only the first piece of a line can start at a line boundary.
      units.push({ text: piece.text, line: index + 1, endsLine: piece.last, rank: pieceIndex === 0 ? rank : 0 })
    })
    previous = line
  })
  return units
}

function boundaryRank(row: number, line: string, previous: string, isDeclaration: DeclarationTest): number {
  if (isDeclaration(row, line)) return 2
  if (previous.trim() === "" && line.trim() !== "") return 1
  return 0
}

// Parsers and languages are cached per process; a failed load stays failed so later calls throw too.
let parserReady: Promise<void> | undefined
const languages = new Map<string, Promise<Language>>()

function ensureParser(): Promise<void> {
  parserReady ??= Parser.init({ locateFile: (fileName: string) => wasmPath(fileName) })
  return parserReady
}

function languageFor(grammar: GrammarSpec): Promise<Language> {
  let language = languages.get(grammar.name)
  if (language === undefined) {
    language = loadLanguage(grammar.name)
    languages.set(grammar.name, language)
  }
  return language
}

async function loadLanguage(name: string): Promise<Language> {
  await ensureParser()
  // A missing or unreadable grammar file rejects here, so the caller sees the error.
  const bytes = await readFile(wasmPath(`tree-sitter-${name}.wasm`))
  return Language.load(bytes)
}

/**
 * 0-based rows where a declaration node starts. Syntax errors are accepted: tree-sitter still parses the rest,
 * and a half-written file in someone's project must not stop the whole index.
 */
async function declarationRows(grammar: GrammarSpec, text: string): Promise<Set<number>> {
  const language = await languageFor(grammar)
  const parser = new Parser()
  try {
    parser.setLanguage(language)
    const tree = parser.parse(text)
    if (tree === null) throw new Error(`tree-sitter returned no tree for ${grammar.name}`)
    try {
      const rows = new Set<number>()
      collectDeclarationRows(tree.rootNode, grammar, rows)
      return rows
    } finally {
      tree.delete()
    }
  } finally {
    parser.delete()
  }
}

/**
 * Walks every node, not only the top level, so methods inside a large class are
 * split points too. A declaration that starts inside another one still counts.
 */
function collectDeclarationRows(node: Node, grammar: GrammarSpec, rows: Set<number>): void {
  if (isDeclarationNode(node, grammar)) rows.add(node.startPosition.row)
  for (const child of node.children) {
    if (child !== null) collectDeclarationRows(child, grammar, rows)
  }
}

function isDeclarationNode(node: Node, grammar: GrammarSpec): boolean {
  if (!grammar.declarations.includes(node.type)) return false
  if (grammar.callKeywords === undefined) return true
  const callee = node.firstChild
  return callee !== null && callee.type === "identifier" && grammar.callKeywords.includes(callee.text)
}

interface Piece {
  text: string
  last: boolean
}

/** Cuts a line into pieces of at most TARGET_CHARS, never splitting a surrogate pair. */
function splitLongLine(line: string): Piece[] {
  const pieces: Piece[] = []
  let start = 0
  do {
    let end = Math.min(start + TARGET_CHARS, line.length)
    if (end < line.length && isHighSurrogate(line.charCodeAt(end - 1))) end -= 1
    pieces.push({ text: line.slice(start, end), last: end === line.length })
    start = end
  } while (start < line.length)
  return pieces
}

function isHighSurrogate(code: number): boolean {
  return code >= 0xd800 && code <= 0xdbff
}

function sizer(units: Unit[]): Sizer {
  const prefix = [0]
  for (const unit of units) {
    prefix.push(prefix[prefix.length - 1] + unit.text.length + (unit.endsLine ? 1 : 0))
  }
  return (from, to) => prefix[to] - prefix[from]
}

/** Greedy packing; each cut takes the best boundary inside the current chunk. */
function planRanges(units: Unit[], sizeOf: Sizer): Range[] {
  const ranges: Range[] = []
  let start = 0
  for (let i = 0; i < units.length; i++) {
    while (start < i && sizeOf(start, i + 1) > TARGET_CHARS) {
      const cut = bestCut(units, sizeOf, start, i)
      ranges.push({ from: start, to: cut })
      start = cut
    }
  }
  if (start < units.length) ranges.push({ from: start, to: units.length })
  return ranges
}

/** Picks a cut in (start, i]: highest rank first, then the latest position. */
function bestCut(units: Unit[], sizeOf: Sizer, start: number, i: number): number {
  let best = i
  for (let cut = start + 1; cut <= i; cut++) {
    if (sizeOf(start, cut) > MAX_CHARS) break
    const leavesEnough = cut === i || sizeOf(cut, i + 1) >= MIN_NEXT_CHARS
    if (leavesEnough && units[cut].rank >= units[best].rank) best = cut
  }
  return best
}

/** Merges a chunk under the minimum into a neighbour when the result still fits. */
function mergeSmallRanges(ranges: Range[], sizeOf: Sizer): Range[] {
  const merged: Range[] = []
  for (const range of ranges) {
    const last = merged[merged.length - 1]
    const eitherSmall = sizeOf(range.from, range.to) < MIN_CHUNK_CHARS || (last !== undefined && sizeOf(last.from, last.to) < MIN_CHUNK_CHARS)
    if (last !== undefined && eitherSmall && sizeOf(last.from, range.to) <= MAX_CHARS) {
      last.to = range.to
    } else {
      merged.push({ ...range })
    }
  }
  return merged
}

function renderChunk(relPath: string, units: Unit[], range: Range): Chunk {
  const parts: string[] = []
  for (let i = range.from; i < range.to; i++) {
    const unit = units[i]
    const newline = unit.endsLine && i < range.to - 1 ? "\n" : ""
    parts.push(unit.text + newline)
  }
  return {
    path: relPath,
    startLine: units[range.from].line,
    endLine: units[range.to - 1].line,
    text: parts.join(""),
  }
}
