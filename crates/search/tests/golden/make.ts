// Regenerates the golden files from the TypeScript code search package.
// Run from the repository root with bun. All data is made up: no real paths, names or keys.
//   bun crates/search/tests/golden/make.ts
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { createFileFilter, listFiles, readIndexable } from "../../../../packages/code-search/src/scan"
import { chunkFile } from "../../../../packages/code-search/src/chunk"
import { IndexingConfig, openOptions } from "../../../../packages/code-search/src/config"

const GOLDEN_DIR = path.join(import.meta.dir)
const TREE_COUNT = 260
/** Trees from this id on use only malformed ignore rules, which the TypeScript package accepts and matches to nothing. */
const MALFORMED_FROM = 220
const CHUNK_COUNT = 110
const VUE_COUNT = 30

/** Seeded generator, so the golden files stay the same on every run. */
function random(seed: number): () => number {
  let state = seed >>> 0
  return () => {
    state = (state + 0x6d2b79f5) | 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

function pick<T>(rnd: () => number, items: readonly T[]): T {
  return items[Math.floor(rnd() * items.length)]!
}

function subset<T>(rnd: () => number, items: readonly T[], min: number, max: number): T[] {
  const count = min + Math.floor(rnd() * (max - min + 1))
  const copy = [...items]
  const out: T[] = []
  while (out.length < count && copy.length > 0) out.push(copy.splice(Math.floor(rnd() * copy.length), 1)[0]!)
  return out
}

const FOLDERS = ["src", "lib", "build", "vendor", "pkg", "docs", "node_modules", "private", "gen", "a", "a/b", "tmp", ".hidden", "pkg/gen", "src/deep/er"]
const NAMES = [
  "index.ts", "main.py", "README.md", "notes.txt", "secret.ts", "keep.ts", "gen.ts", "x.log", "app.go", "Main.JAVA",
  "data.json", "script.SH", "Makefile", ".env", "file.tsx", "a.ts", "b.ts", "c.ts", "image.png", "archive.tar.gz",
  "noext", "dot.", "upper.RS", "keep.gen.ts", "lib.rs", "mod.py", "page.vue", "style.css", "tool.R", "x.TS",
]
const IGNORE_NAMES = [".gitignore", ".opencodeignore", ".yukioshiignore", ".kilocodeignore"]
const PATTERNS = [
  "*.log", "build/", "!keep.ts", "/top.py", "**/gen/", "tmp*", "secret.ts", "*.md", "!important.md", "[ab].ts",
  "dir?/", "\\#hash", "# comment", "", "trailing  ", "  spaced.ts", "*.gen.ts", "!keep.gen.ts", "a/b/", "!a.ts",
  "*.json", "vendor/", "/lib", "*.TS", "*.py", "[", "x[]", "*.{ts}", "!",
]
/** Rules the TypeScript package accepts without throwing; most match nothing, and the rest of the file still counts. */
const MALFORMED = ["[", "a[", "[z-a].ts", "x[]", "!", "\\", "*.{ts}", "(", "**/", "a/**/b", "!!x", "b[", "[!]", "[ab].ts"]
const EXTENSION_POOL = [".ts", ".py", "TS", "log", "md", "go", "rs", "json", "java", "tsx", "txt", "R"]
const BODIES = [
  "export const value = 1\n",
  "def run():\n    return 2\n",
  "# Heading\n\ntext body\n",
  "\u00e9t\u00e9 \u4f60\u597d \ud83d\ude00\n",
  "\x00binary-looking\n",
]

interface TreeFile {
  path: string
  hex: string
}

interface TreeCase {
  id: number
  extensions: string[] | null
  dirs: string[]
  files: TreeFile[]
  globalIgnore: string | null
  infoExclude: string | null
  expect: { listed: string[]; skipped: string[]; reads: Record<string, string | null> }
}

function hex(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("hex")
}

function randomContent(rnd: () => number): Uint8Array {
  const roll = rnd()
  if (roll < 0.08) return new Uint8Array([0x41, 0x00, 0x42])
  if (roll < 0.12) return new Uint8Array([0x61, 0xff, 0xfe, 0x62, 0x0a])
  return Buffer.from(pick(rnd, BODIES) + (rnd() < 0.3 ? "x".repeat(Math.floor(rnd() * 200)) : ""))
}

function ignoreText(rnd: () => number, pool: readonly string[] = PATTERNS): string {
  return subset(rnd, pool, 1, 4).join("\n") + "\n"
}

function makeTreeSpec(id: number, rnd: () => number): Omit<TreeCase, "expect"> {
  const dirs = ["", ...subset(rnd, FOLDERS, 2, 7)]
  const files: TreeFile[] = []
  const seen = new Set<string>()
  for (const dir of dirs) {
    for (const name of subset(rnd, NAMES, 1, 6)) {
      const rel = dir === "" ? name : `${dir}/${name}`
      if (seen.has(rel)) continue
      seen.add(rel)
      files.push({ path: rel, hex: hex(randomContent(rnd)) })
    }
  }
  for (const dir of dirs) {
    for (const name of IGNORE_NAMES) {
      if (rnd() < 0.25) {
        const rel = dir === "" ? name : `${dir}/${name}`
        seen.add(rel)
        const pool = id >= MALFORMED_FROM ? MALFORMED : PATTERNS
        files.push({ path: rel, hex: hex(Buffer.from(ignoreText(rnd, pool))) })
      }
    }
  }
  const extensions = rnd() < 0.3 ? null : subset(rnd, EXTENSION_POOL, 1, 4)
  return {
    id,
    extensions,
    dirs: dirs.filter((dir) => dir !== ""),
    files,
    globalIgnore: rnd() < 0.3 ? ignoreText(rnd, id >= MALFORMED_FROM ? MALFORMED : PATTERNS) : null,
    infoExclude: rnd() < 0.3 ? ignoreText(rnd, id >= MALFORMED_FROM ? MALFORMED : PATTERNS) : null,
  }
}

async function runTree(spec: Omit<TreeCase, "expect">, tmp: string): Promise<TreeCase["expect"]> {
  const base = path.join(tmp, `tree-${spec.id}`)
  const root = path.join(base, "project")
  const home = path.join(base, "home")
  await mkdir(root, { recursive: true })
  await mkdir(home, { recursive: true })
  for (const dir of spec.dirs) await mkdir(path.join(root, dir), { recursive: true })
  for (const file of spec.files) {
    await mkdir(path.dirname(path.join(root, file.path)), { recursive: true })
    await writeFile(path.join(root, file.path), Buffer.from(file.hex, "hex"))
  }
  if (spec.globalIgnore !== null) {
    await mkdir(path.join(home, ".config", "git"), { recursive: true })
    await writeFile(path.join(home, ".config", "git", "ignore"), spec.globalIgnore)
  }
  if (spec.infoExclude !== null) {
    await mkdir(path.join(root, ".git", "info"), { recursive: true })
    await writeFile(path.join(root, ".git", "info", "exclude"), spec.infoExclude)
  }
  process.env.HOME = home
  delete process.env.XDG_CONFIG_HOME
  delete process.env.GIT_CONFIG_GLOBAL

  const skipped: string[] = []
  const onSkip = (rel: string) => void skipped.push(rel)
  const filter = await createFileFilter(root, spec.extensions ?? undefined, onSkip)
  const listed = await listFiles(root, filter, onSkip)
  const reads: Record<string, string | null> = {}
  for (const file of spec.files) reads[file.path] = (await readIndexable(root, file.path, onSkip)) ?? null
  await rm(base, { recursive: true, force: true })
  return { listed, skipped, reads }
}

async function makeScanGolden(tmp: string): Promise<void> {
  const cases: TreeCase[] = []
  for (let id = 0; id < TREE_COUNT; id++) {
    const rnd = random(1000 + id)
    const spec = makeTreeSpec(id, rnd)
    cases.push({ ...spec, expect: await runTree(spec, tmp) })
  }
  await writeFile(path.join(GOLDEN_DIR, "scan.json"), JSON.stringify({ cases }, null, 1) + "\n")
}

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

const EXTRA_EXTENSIONS = [".md", ".markdown", ".mdx", ".txt", ".json", ".yaml", ".yml", ".ini", ".xml", ".gradle", ".hs", ".lua", ".elm", ".ql", ".kts", ".cxx", ".hh", ".hxx", ".mjs", ".cjs", ".ml", ".mli", ".el", ".res", ".resi", ".tla", ".rdl", ".sol", ".m", ".htm", ".bash", ".zsh", ".exs", ".hpp", ".h", ".cc", ".jsx", ".scala", ".sh", ".vue", ".css", ".toml"]
const GENERIC = ["function f() {\n  return 1\n}\n", "def f():\n    return 1\n", "# Title\n\nSome text here.\n", "key: value\nlist:\n  - a\n", "plain words only\n"]
const FILLER = ["\u4f60\u597d\u4e16\u754c", "caf\u00e9", "\ud83d\ude00\ud83c\udf89", "tab\tseparated", "x".repeat(60)]

function mutate(rnd: () => number, base: string): string {
  let text = base.repeat(1 + Math.floor(rnd() * 30))
  if (rnd() < 0.3) text = text.replace(/\n/g, "\n\n")
  if (rnd() < 0.15) text = text.replace(/\n/g, "\r\n")
  if (rnd() < 0.2) text += pick(rnd, FILLER).repeat(1 + Math.floor(rnd() * 400)) + "\n"
  if (rnd() < 0.1) text = "\ufeff" + text
  if (rnd() < 0.1) text = "   \n\n   \n"
  return text
}

const VUE_BLOCKS = [
  '<template>\n  <div class="card">\n    <span v-if="ok">yes</span>\n    <template v-else><p>no</p></template>\n  </div>\n</template>\n',
  '<script setup lang="ts">\nimport { ref } from "vue"\nconst count = ref(0)\nexport function bump() { count.value += 1 }\n</script>\n',
  '<style scoped>\n.card { color: red; }\n.card span { margin: 0; }\n</style>\n',
  "<!-- a comment block between sections -->\n",
  '<template>\n  <ul>\n    <li v-for="item in items">{{ item }}</li>\n  </ul>\n</template>\n',
  '<script>\nexport default {\n  name: "Panel",\n  data() { return { open: false } }\n}\n</script>\n',
]

function vueFile(rnd: () => number): string {
  const count = 2 + Math.floor(rnd() * 4)
  return Array.from({ length: count }, () => pick(rnd, VUE_BLOCKS) + (rnd() < 0.3 ? "\n" : "")).join("")
}

async function makeChunkGolden(): Promise<void> {
  const grammarNames = Object.keys(SAMPLES)
  const cases: { path: string; text: string; chunks: unknown[] }[] = []
  for (let index = 0; index < VUE_COUNT; index++) {
    const rnd = random(9000 + index)
    const text = mutate(rnd, vueFile(rnd))
    const path = `component${index}.vue`
    cases.push({ path, text, chunks: await chunkFile(path, text) })
  }
  for (let index = 0; index < CHUNK_COUNT; index++) {
    const rnd = random(5000 + index)
    let relPath: string
    let base: string
    if (index < grammarNames.length) {
      const name = grammarNames[index]!
      relPath = `sample${extensionOf(name)}`
      base = SAMPLES[name]!
    } else {
      relPath = `file${pick(rnd, EXTRA_EXTENSIONS)}`
      base = pick(rnd, [...Object.values(SAMPLES), ...GENERIC])
    }
    const text = mutate(rnd, base)
    cases.push({ path: relPath, text, chunks: await chunkFile(relPath, text) })
  }
  await writeFile(path.join(GOLDEN_DIR, "chunk.json"), JSON.stringify({ cases }, null, 1) + "\n")
}

const GRAMMAR_EXTENSION: Record<string, string> = {
  javascript: ".js", typescript: ".ts", tsx: ".tsx", python: ".py", go: ".go", rust: ".rs", java: ".java", c: ".c",
  cpp: ".cpp", c_sharp: ".cs", ruby: ".rb", php: ".php", swift: ".swift", kotlin: ".kt", scala: ".scala", dart: ".dart",
  elixir: ".ex", ocaml: ".ml", zig: ".zig", solidity: ".sol", objc: ".m", vue: ".vue", html: ".html", css: ".css",
  toml: ".toml", bash: ".sh", elisp: ".el", rescript: ".res", tlaplus: ".tla", systemrdl: ".rdl",
}

function extensionOf(name: string): string {
  return GRAMMAR_EXTENSION[name] ?? ".txt"
}

const CONFIG_SNIPPETS: Record<string, unknown>[] = [
  {}, { enabled: true }, { unknownKey: 1 }, { provider: "openai" }, { provider: "openai", openai: { apiKey: "sk-test-1234" } },
  { provider: "openai", openai: { apiKey: "sk-test-1234", extra: "x" } }, { provider: "gemini" },
  { provider: "gemini", gemini: { apiKey: "g-test-key" } }, { provider: "ollama" }, { provider: "ollama", ollama: { baseUrl: "http://localhost:11434" } },
  { provider: "openai-compatible", model: "embed-1" }, { provider: "openai-compatible", "openai-compatible": { baseUrl: "https://example.test/v1" } },
  { provider: "openai-compatible", model: "embed-1", "openai-compatible": { baseUrl: "https://example.test/v1/embeddings", apiKey: "k-test" } },
  { provider: "bedrock", model: null, bedrock: { region: "eu-west-1", profile: "work" } }, { provider: "bedrock", bedrock: { region: null } },
  { provider: "openrouter", openrouter: { apiKey: "or-test", specificProvider: "fast" } }, { provider: "voyage", voyage: { apiKey: "v-test" } },
  { provider: "mistral", mistral: { apiKey: "m-test" } }, { provider: "vercel-ai-gateway", "vercel-ai-gateway": { apiKey: "va-test" } },
  { provider: "nope" }, { searchMinScore: 1.5 }, { searchMinScore: 0 }, { searchMaxResults: 0 }, { embeddingBatchSize: 2.5 },
  { dimension: null }, { dimension: 768 }, { fileExtensions: ["TS", ".py", "ts", " .Go "] }, { fileExtensions: [] }, { fileExtensions: ["."] },
  { fileExtensions: ["py"] }, { vectorStore: "qdrant", qdrant: { url: "http://qdrant.test:6333", apiKey: "q-test" } },
  { vectorStore: "lancedb", lancedb: { directory: "/var/tmp/lance-test" } }, { vectorStore: "chroma" }, { lancedb: { dir: "x" } },
  { scannerMaxBatchRetries: 5, searchMaxResults: 20, embeddingBatchSize: 30, model: "m-1" }, { model: null, provider: "gemini", gemini: { apiKey: "g" } },
  { openai: null }, { provider: "openai", openai: { apiKey: null } }, { provider: "openai", openai: {} }, { gemini: { apiKey: 5 } },
  { fileExtensions: "ts" }, { provider: "openai", openai: { apiKey: "sk-test-1234" }, bedrock: { region: "r" } },
]

async function makeConfigGolden(): Promise<void> {
  const cases = CONFIG_SNIPPETS.map((input) => {
    const parsed = IndexingConfig.safeParse(input)
    if (!parsed.success) return { input, parsed: false }
    const result = openOptions(parsed.data)
    return { input, parsed: true, result: JSON.parse(JSON.stringify(result)) }
  })
  await writeFile(path.join(GOLDEN_DIR, "config.json"), JSON.stringify({ cases }, null, 1) + "\n")
}

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(process.env.TMPDIR ?? os.tmpdir(), "search-golden-"))
  try {
    await makeScanGolden(tmp)
    await makeChunkGolden()
    await makeConfigGolden()
  } finally {
    await rm(tmp, { recursive: true, force: true })
  }
}

await main()
