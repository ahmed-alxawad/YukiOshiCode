// Regenerates export/index.sqlite and export/answers.json: a LanceDB index written by the TypeScript store on made-up
// files, moved to the local SQLite file by exportLanceToLocal, and the answers of the LanceDB search for fixed queries.
// The Rust local store must read the SQLite file and give the same answers.
// Run: bun crates/search/tests/golden/export-make.ts
// All data is made up: no real paths, names or keys.
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { exportLanceToLocal } from "../../../../packages/code-search/src/store/export-local"
import { openLanceStore } from "../../../../packages/code-search/src/store/lancedb"
import type { StoredChunk } from "../../../../packages/code-search/src/types"

const DIMENSION = 8
const MODEL = "golden-model"
const OUT = path.join(import.meta.dir, "export")

/** A fixed pseudo-random generator, so the data is the same on every run. */
function generator(seed: number): () => number {
  let state = seed
  return () => {
    state = (state * 1103515245 + 12345) % 2147483648
    return state / 2147483648 - 0.5
  }
}

const random = generator(7)
const vector = (): number[] => Array.from({ length: DIMENSION }, () => Math.round(random() * 1000) / 1000)

const files: Record<string, { hash: string; chunks: number }> = {
  "src/parse.ts": { hash: "h-parse", chunks: 4 },
  "src/totals.ts": { hash: "h-totals", chunks: 3 },
  "src/render/page.tsx": { hash: "h-page", chunks: 5 },
  "notes/it's empty.md": { hash: "h-empty", chunks: 0 },
  "docs/guide.md": { hash: "h-guide", chunks: 4 },
  "lib/zeros.ts": { hash: "h-zeros", chunks: 1 },
  "lib/dupes.ts": { hash: "h-dupes", chunks: 3 },
  "tools/cli.py": { hash: "h-cli", chunks: 6 },
}

const store = await mkdtemp(path.join(process.env.TMPDIR ?? os.tmpdir(), "golden-export-"))
try {
  const lance = path.join(store, "lance")
  const writer = await openLanceStore({ directory: lance, dimension: DIMENSION, model: MODEL })
  const stored: StoredChunk[] = []
  for (const [file, info] of Object.entries(files)) {
    const chunks: StoredChunk[] = []
    for (let index = 0; index < info.chunks; index++) {
      const startLine = index * 10 + 1
      const isZeroRow = file === "lib/zeros.ts"
      const isDuplicate = file === "lib/dupes.ts" && index > 0
      const value = isZeroRow ? new Array(DIMENSION).fill(0) : isDuplicate ? stored[0]!.vector : vector()
      chunks.push({ path: file, startLine, endLine: startLine + 3, text: `${file} part ${index}`, vector: value })
    }
    await writer.replaceFile(file, info.hash, chunks)
    stored.push(...chunks)
  }
  await writer.close()

  await rm(path.join(OUT, "index.sqlite"), { force: true })
  const summary = await exportLanceToLocal({ source: lance, target: path.join(OUT, "index.sqlite") })

  const reader = await openLanceStore({ directory: lance, dimension: DIMENSION, model: MODEL })
  const queries = [
    { name: "close match", vector: stored[2]!.vector, limit: 5, minScore: 0 },
    { name: "with a threshold", vector: vector(), limit: 6, minScore: 0.2 },
    { name: "limit one", vector: vector(), limit: 1, minScore: -1 },
    { name: "many hits", vector: vector(), limit: 40, minScore: -1 },
    { name: "ties from duplicates", vector: stored[0]!.vector, limit: 4, minScore: 0 },
    { name: "no threshold passes", vector: vector(), limit: 3, minScore: 0.99 },
  ]
  const answers = []
  for (const query of queries) {
    const hits = await reader.search(query.vector, { limit: query.limit, minScore: query.minScore })
    const exact = bruteForce(stored, query.vector, query.limit, query.minScore)
    answers.push({
      name: query.name,
      vector: query.vector,
      limit: query.limit,
      minScore: query.minScore,
      hits,
      bruteForceAgrees: sameOrder(hits, exact),
    })
  }
  await reader.close()

  await writeFile(
    path.join(OUT, "answers.json"),
    JSON.stringify({ model: MODEL, dimension: DIMENSION, summary, files, answers }, null, 2) + "\n",
  )
  console.log(JSON.stringify({ summary, hits: answers.map((answer) => [answer.name, answer.hits.length, answer.bruteForceAgrees]) }))
} finally {
  await rm(store, { recursive: true, force: true })
}

interface Hit {
  path: string
  startLine: number
  endLine: number
  text: string
  score: number
}

/** Exact cosine search over the known rows, with the same limit-then-threshold rule. */
function bruteForce(rows: StoredChunk[], query: number[], limit: number, minScore: number): Hit[] {
  const norm = (values: number[]) => Math.sqrt(values.reduce((sum, value) => sum + value * value, 0))
  const scored = rows
    .map((row) => {
      const denominator = norm(query) * norm(row.vector)
      const score = denominator === 0 ? Number.NaN : row.vector.reduce((sum, value, index) => sum + value * query[index]!, 0) / denominator
      return { path: row.path, startLine: row.startLine, endLine: row.endLine, text: row.text, score }
    })
    .filter((hit) => Number.isFinite(hit.score))
    .sort((left, right) => right.score - left.score)
  return scored.slice(0, limit).filter((hit) => hit.score >= minScore)
}

/** Same rows in the same order, scores aside (ties may come in either order). */
function sameOrder(hits: Hit[], exact: Hit[]): boolean {
  if (hits.length !== exact.length) return false
  return hits.every((hit, index) => hit.path === exact[index]!.path && hit.startLine === exact[index]!.startLine)
}
