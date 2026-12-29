// Regenerates engine.json: complete code search runs of the TypeScript engine on 10 made-up projects.
// Each run uses a local fake embeddings server and a local fake Qdrant server, both started here.
// Run: bun crates/search/tests/golden/engine-make.ts
// All data is made up: no real paths, names or keys.
import { mkdir, mkdtemp, rename, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { CodeSearch } from "../../../../packages/code-search/src/engine"
import { createEmbedder } from "../../../../packages/code-search/src/embed"
import { openQdrantStore } from "../../../../packages/code-search/src/store/qdrant"
import { openLanceStore } from "../../../../packages/code-search/src/store/lancedb"
import type { SearchHit } from "../../../../packages/code-search/src/types"

// `bun engine-make.ts lance` records the same scenario with the LanceDB store, for the Rust local store.
const LANCE = process.argv[2] === "lance"
const GOLDEN_FILE = path.join(import.meta.dir, LANCE ? "engine-lance.json" : "engine.json")
const DIMENSION = 8
const LIMIT = 10
const QUERIES = ["parse the config value", "total of the items", "render the page", "empty notes"]

type Entry = { path: string; startLine: number; endLine: number; text: string; hash: string; marker?: true }
type Op = { op: "write"; path: string; text: string } | { op: "remove"; path: string } | { op: "rename"; from: string; to: string }

/** Deterministic vector of integer features; the same function is in the Rust fake. */
function vectorOf(text: string): number[] {
  const count = (ch: string) => text.split(ch).length - 1
  return [text.length % 97, count("a"), count("e"), count("o"), count("\n"), count("{"), count("("), 1]
}

function cosine(a: number[], b: number[]): number {
  const dot = a.reduce((sum, value, index) => sum + value * (b[index] ?? 0), 0)
  const norm = (v: number[]) => Math.sqrt(v.reduce((sum, value) => sum + value * value, 0))
  return dot / (norm(a) * norm(b))
}

/** One server for the embeddings and the Qdrant REST paths the store uses. */
function startFakes() {
  const collections = new Map<string, { size: number; points: any[] }>()
  const server = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url)
      const body = request.method === "GET" ? undefined : await request.json().catch(() => undefined)
      if (url.pathname === "/v1/embeddings") {
        const data = (body.input as string[]).map((text, index) => ({ index, embedding: vectorOf(text) }))
        return Response.json({ data })
      }
      return qdrant(collections, request.method, url.pathname, body)
    },
  })
  return { url: `http://127.0.0.1:${server.port}`, collections, stop: () => server.stop(true) }
}

function qdrant(collections: Map<string, any>, method: string, pathname: string, body: any): Response {
  const match = /^\/collections\/([^/]+)(\/.*)?$/.exec(pathname)
  if (!match) return Response.json({ status: "not found" }, { status: 404 })
  const name = match[1]!
  const rest = match[2] ?? ""
  if (rest === "" && method === "GET") {
    const found = collections.get(name)
    return found
      ? Response.json({ result: { config: { params: { vectors: { size: found.size } } } } })
      : Response.json({ status: "not found" }, { status: 404 })
  }
  if (rest === "" && method === "PUT") {
    collections.set(name, { size: body.vectors.size, points: [] })
    return Response.json({ result: true })
  }
  if (rest === "" && method === "DELETE") {
    collections.delete(name)
    return Response.json({ result: true })
  }
  const collection = collections.get(name)
  if (!collection) return Response.json({ status: "not found" }, { status: 404 })
  if (rest === "/points" && method === "PUT") {
    for (const point of body.points) {
      collection.points = collection.points.filter((existing: any) => existing.id !== point.id)
      collection.points.push(point)
    }
    return Response.json({ result: { status: "completed" } })
  }
  if (rest.startsWith("/points/delete") && method === "POST") {
    const value = body.filter.must[0].match.value
    collection.points = collection.points.filter((point: any) => point.payload.path !== value)
    return Response.json({ result: { status: "completed" } })
  }
  if (rest === "/points/scroll") return Response.json({ result: { points: collection.points, next_page_offset: null } })
  if (rest === "/points/search") {
    const hits = collection.points
      .filter((point: any) => point.payload.marker !== true)
      .map((point: any) => ({ score: cosine(point.vector, body.vector), payload: point.payload }))
      .filter((hit: any) => hit.score >= body.score_threshold)
      .sort((a: any, b: any) => b.score - a.score)
      .slice(0, body.limit)
    return Response.json({ result: hits })
  }
  return Response.json({ status: "unsupported" }, { status: 400 })
}

/** Stored entries of a collection, without point ids, in a fixed order. */
function entriesOf(collections: Map<string, any>, name: string): Entry[] {
  const points: any[] = collections.get(name)?.points ?? []
  const entries = points.map((point) => {
    const p = point.payload
    const entry: Entry = { path: p.path, startLine: p.startLine, endLine: p.endLine, text: p.text, hash: p.hash }
    if (p.marker === true) entry.marker = true
    return entry
  })
  return entries.sort((a, b) => a.path.localeCompare(b.path) || a.startLine - b.startLine || a.text.localeCompare(b.text))
}

function projectFiles(index: number): Record<string, string> {
  const files: Record<string, string> = {}
  const lines = (count: number, make: (i: number) => string) => Array.from({ length: count }, (_, i) => make(i)).join("\n") + "\n"
  files["src/index.ts"] = lines(4 + index, (i) => `export function step${index}_${i}(a: number) {\n  return a * ${i + 2}\n}\n`)
  files["src/config.ts"] = `export const name${index} = "project ${index}"\nexport function parseConfig${index}(text: string) {\n  return text.trim()\n}\n`
  files["lib/totals.py"] = lines(3 + (index % 4), (i) => `def total_items_${i}(items):\n    return sum(items) + ${i}\n`)
  files["docs/readme.md"] = `# Project ${index}\n\nRender the page and list the notes.\n`
  if (index % 3 === 0) files["src/big.ts"] = lines(60, (i) => `export function big${index}_${i}(value: number) {\n  return value + ${i} * ${index + 1}\n}\n`)
  if (index % 4 === 1) files["src/empty.ts"] = ""
  return files
}

function operationsFor(index: number): Op[] {
  const ops: Op[] = [
    { op: "write", path: "src/index.ts", text: `export function changed${index}() {\n  return "changed"\n}\n` },
    { op: "remove", path: "lib/totals.py" },
    { op: "rename", from: "docs/readme.md", to: "docs/guide.md" },
    { op: "write", path: "src/added.ts", text: `export const added${index} = ${index}\n` },
  ]
  return ops
}

async function writeProject(root: string, files: Record<string, string>) {
  for (const [rel, text] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(root, rel)), { recursive: true })
    await writeFile(path.join(root, rel), text)
  }
}

async function applyOps(root: string, ops: Op[]) {
  for (const op of ops) {
    if (op.op === "write") {
      await mkdir(path.dirname(path.join(root, op.path)), { recursive: true })
      await writeFile(path.join(root, op.path), op.text)
    } else if (op.op === "remove") {
      await rm(path.join(root, op.path))
    } else {
      await rename(path.join(root, op.from), path.join(root, op.to))
    }
  }
}

async function run(fakes: ReturnType<typeof startFakes>, root: string, collection: string, scenario: string, lanceRoot: string) {
  const embedder = createEmbedder({ provider: "openai-compatible", baseUrl: `${fakes.url}/v1`, model: "fake-model" })
  const store = LANCE
    ? await openLanceStore({ directory: path.join(lanceRoot, collection), dimension: DIMENSION, model: "fake-model" })
    : await openQdrantStore({ url: fakes.url, collection, dimension: DIMENSION })
  const engine = new CodeSearch(root, embedder, store, {
    extensions: [".ts", ".py", ".md"],
    watch: false,
    retryDelayMs: 0,
    minScore: 0,
    maxResults: LIMIT,
  })
  await engine.start()
  const answers: { query: string; hits: SearchHit[] }[] = []
  for (const query of QUERIES) {
    const hits = await engine.search(query, LIMIT)
    answers.push({ query, hits: hits.map((hit) => ({ path: hit.path, startLine: hit.startLine, endLine: hit.endLine, text: hit.text, score: hit.score })) })
  }
  const status = engine.status()
  const hashes = Object.fromEntries(await store.fileHashes())
  await engine.dispose()
  if (LANCE) return { scenario, state: status.state, entries: [], hashes, answers }
  return { scenario, state: status.state, entries: entriesOf(fakes.collections, collection), answers }
}

const PROJECT_COUNT = 10
const fakes = startFakes()
const base = await mkdtemp(path.join(os.tmpdir(), "golden-engine-"))
const lanceRoot = path.join(base, "lance")
const projects: unknown[] = []
try {
  for (let index = 0; index < PROJECT_COUNT; index++) {
    const root = path.join(base, `project-${index}`)
    const files = projectFiles(index)
    await writeProject(root, files)
    const collection = `project-${index}`
    const first = await run(fakes, root, collection, "first", lanceRoot)
    const ops = operationsFor(index)
    await applyOps(root, ops)
    const second = await run(fakes, root, collection, "after-changes", lanceRoot)
    projects.push({ name: collection, extensions: [".ts", ".py", ".md"], files, queries: QUERIES, operations: ops, runs: [first, second] })
  }
} finally {
  await rm(base, { recursive: true, force: true })
  fakes.stop()
}
await writeFile(GOLDEN_FILE, JSON.stringify({ dimension: DIMENSION, limit: LIMIT, projects }, null, 2) + "\n")
console.log(`wrote ${projects.length} projects to ${GOLDEN_FILE}`)
