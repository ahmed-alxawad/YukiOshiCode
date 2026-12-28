import { describe, expect, test } from "bun:test"
import { DEFAULT_EXTENSIONS } from "../src/scan"
import { chunkFile } from "../src/chunk"
import { GRAMMARS, grammarForPath } from "../src/grammars"
import { GRAMMAR_NAMES } from "../src/files"

const MAX_CHARS = 1150

function functionBlock(index: number): string {
  return `export function handler${index}() {\n  return ${index} * 2 // padding padding padding padding\n}\n`
}

describe("chunkFile", () => {
  test("returns no chunks for an empty file", async () => {
    expect(await chunkFile("a.ts", "")).toEqual([])
  })

  test("keeps a small file as one chunk with 1-based inclusive lines", async () => {
    const chunks = await chunkFile("a.ts", "const a = 1\nconst b = 2\n")
    expect(chunks).toEqual([{ path: "a.ts", startLine: 1, endLine: 2, text: "const a = 1\nconst b = 2" }])
  })

  test("never produces a chunk over the tolerance and covers every line", async () => {
    const text = Array.from({ length: 80 }, (_, i) => functionBlock(i)).join("\n")
    const chunks = await chunkFile("a.ts", text)
    expect(chunks.length).toBeGreaterThan(1)
    for (const chunk of chunks) expect(chunk.text.length).toBeLessThanOrEqual(MAX_CHARS)
    expect(chunks[0].startLine).toBe(1)
    expect(chunks[chunks.length - 1].endLine).toBe(text.split("\n").length - (text.endsWith("\n") ? 1 : 0))
  })

  test("prefers to start chunks at top-level declarations", async () => {
    const text = Array.from({ length: 40 }, (_, i) => functionBlock(i)).join("\n")
    const lines = text.split("\n")
    for (const chunk of (await chunkFile("a.ts", text)).slice(1)) {
      expect(lines[chunk.startLine - 1].startsWith("export function")).toBe(true)
    }
  })

  test("splits markdown before headings", async () => {
    const section = (i: number) => `# Section ${i}\n\n${"Some body text. ".repeat(30)}\n`
    const text = Array.from({ length: 6 }, (_, i) => section(i)).join("")
    const chunks = await chunkFile("notes.md", text)
    expect(chunks.length).toBeGreaterThan(1)
    for (const chunk of chunks.slice(1)) expect(chunk.text.startsWith("# Section")).toBe(true)
  })

  test("cuts a single very long line into pieces without losing text", async () => {
    const line = "x".repeat(5000)
    const chunks = await chunkFile("data.txt", line)
    for (const chunk of chunks) expect(chunk.text.length).toBeLessThanOrEqual(MAX_CHARS)
    expect(chunks.map((chunk) => chunk.text).join("")).toBe(line)
    expect(chunks.every((chunk) => chunk.startLine === 1 && chunk.endLine === 1)).toBe(true)
  })

  test("does not split a surrogate pair in a long line", async () => {
    const line = "a".repeat(999) + "😀".repeat(10)
    const chunks = await chunkFile("data.txt", line)
    expect(chunks.map((chunk) => chunk.text).join("")).toBe(line)
  })

  test("merges fragments under 50 characters into a neighbour", async () => {
    const text = `${functionBlock(0)}\n${"y".repeat(40)}\n${functionBlock(1)}`
    const chunks = await chunkFile("a.ts", text)
    for (const chunk of chunks) expect(chunk.text.length).toBeGreaterThanOrEqual(50)
  })

  test("drops chunks that are only whitespace", async () => {
    expect(await chunkFile("a.txt", "   \n\n   \n")).toEqual([])
  })
})

/** One small valid sample per grammar. A grammar that fails to load or parse fails its test. */
const SAMPLES: Record<string, string> = {
  javascript: "function f() { return 1 }\n",
  typescript: "interface A { x: number }\n",
  tsx: "const x = <div>hi</div>\n",
  python: "def f():\n    return 1\n",
  go: "package main\n\nfunc f() int { return 1 }\n",
  rust: "fn f() -> i32 { 1 }\n",
  java: "class A { int f() { return 1; } }\n",
  c: "int f(void) { return 1; }\n",
  cpp: "int f() { return 1; }\n",
  c_sharp: "class A { int F() { return 1; } }\n",
  ruby: "class A\n  def f\n    1\n  end\nend\n",
  php: "<?php\nfunction f() { return 1; }\n",
  swift: "func f() -> Int {\n    return 1\n}\n",
  kotlin: "fun f(): Int = 1\n",
  scala: "object A {\n  def f: Int = 1\n}\n",
  dart: "class A {\n  int f() => 1;\n}\n",
  elixir: "defmodule A do\n  def f(x), do: x\nend\n",
  ocaml: "let f x = x + 1\n",
  zig: "pub fn f() u8 {\n    return 1;\n}\n",
  solidity: "pragma solidity ^0.8.0;\ncontract A {\n    uint256 public x;\n}\n",
  objc: "@interface A : NSObject\n- (int)f;\n@end\n",
  vue: "<template>\n  <div>hi</div>\n</template>\n<script>\nexport default {}\n</script>\n",
  html: "<html><body><p>hi</p></body></html>\n",
  css: "a { color: red; }\n",
  toml: "[a]\nb = 1\n",
  bash: "f() {\n  echo hi\n}\n",
  elisp: "(defun f (x) x)\n",
  rescript: "let f = x => x + 1\n",
  tlaplus: "---- MODULE A ----\nEXTENDS Naturals\nFoo == 1\n====\n",
  systemrdl: "reg my_reg {\n  field { sw=rw; } f[7:0];\n};\n",
}

/** Repeats a sample past one chunk. A PHP open tag is kept once, at the top. */
function repeatSample(sample: string): string {
  const header = sample.startsWith("<?php\n") ? "<?php\n" : ""
  const body = sample.slice(header.length)
  return header + Array.from({ length: Math.ceil(2000 / body.length) }, () => body).join("\n")
}

describe("tree-sitter grammars", () => {
  test("has a sample for every grammar name", () => {
    expect(Object.keys(SAMPLES).sort()).toEqual([...GRAMMAR_NAMES].sort())
  })

  for (const name of GRAMMAR_NAMES) {
    test(`loads and splits a ${name} sample`, async () => {
      const extension = GRAMMARS.find((grammar) => grammar.name === name)!.extensions[0]
      // Repeat the sample so the file is larger than one chunk and must be split.
      const text = repeatSample(SAMPLES[name])
      const chunks = await chunkFile(`sample${extension}`, text)
      expect(chunks.length).toBeGreaterThan(1)
      expect(chunks.map((chunk) => chunk.text).join("\n")).toContain(SAMPLES[name].trim())
    })
  }

  test("maps every default extension that has a grammar", () => {
    // Markdown, Haskell and Lua use the regex fallback (see grammars.ts).
    const withoutGrammar = new Set([".md", ".hs", ".lua"])
    for (const ext of DEFAULT_EXTENSIONS) {
      if (withoutGrammar.has(ext)) continue
      expect(grammarForPath(`file${ext}`)).toBeDefined()
    }
  })

  test("still splits a file with a syntax error", async () => {
    const chunks = await chunkFile("broken.ts", "function (((\n")
    expect(chunks.map((chunk) => chunk.text).join("")).toContain("function (((")
  })

  test("splits a large class at its methods", async () => {
    const methods = Array.from({ length: 30 }, (_, i) => `  method${i}() {\n    return ${i} // padding padding padding\n  }\n`).join("\n")
    const text = `export class Big {\n${methods}}\n`
    const lines = text.split("\n")
    const chunks = await chunkFile("big.ts", text)
    expect(chunks.length).toBeGreaterThan(1)
    for (const chunk of chunks.slice(1)) expect(lines[chunk.startLine - 1].trim().startsWith("method")).toBe(true)
  })
})
