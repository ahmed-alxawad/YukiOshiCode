// Regenerates graph.json: the code graph outputs of the TypeScript packages/code-graph, for made-up projects.
// Run from the repository root with bun: bun crates/search/tests/golden/graph-make.ts
import { writeFileSync } from "node:fs"
import path from "node:path"
import { GraphStore } from "../../../../packages/code-graph/src/graph-store"
import { LocalSymbolGraphProvider, mapGraphifyGraph, type LocalGraphFile } from "../../../../packages/code-graph/src/providers"

const OUT = path.join(import.meta.dir, "graph.json")
const PROJECTS = 20
const KINDS = ["function", "class", "interface", "type", "variable", "method", "module", "enum", "other"] as const
const NAMES = ["Login", "login", "UserRepo", "connect", "parse_config", "render", "Router", "routes", "helper", "Cache", "cache", "x", "api_v2", "ALPHA", "beta"]
const DIRS = ["src", "src/auth", "src/users", "lib", "lib/Util", "test", "pkg-a", "pkg_b", "Docs", "app/ui"]
const FILE_NAMES = ["index.ts", "Main.ts", "auth.ts", "Repo.py", "util.go", "api.rs", "view.tsx", "a.ts", "B.ts", "c-d.ts", "e_f.ts", "g.test.ts"]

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

function makeProject(index: number): { files: LocalGraphFile[]; builtAt: string } {
  const rnd = random(7000 + index)
  const count = 3 + Math.floor(rnd() * 3)
  const paths = new Set<string>()
  while (paths.size < count) paths.add(`${pick(rnd, DIRS)}/${pick(rnd, FILE_NAMES)}`)
  const list = [...paths]
  const files: LocalGraphFile[] = list.map((file) => {
    const imports = list.filter(() => rnd() < 0.35 && true).filter((target) => target !== file).slice(0, 3)
    const symbols = Array.from({ length: Math.floor(rnd() * 4) }, (_, i) => ({
      name: pick(rnd, NAMES),
      kind: pick(rnd, KINDS),
      line: i + 1 + Math.floor(rnd() * 40),
      exported: rnd() < 0.5,
    }))
    const tests = rnd() < 0.2 ? [pick(rnd, list)] : undefined
    return { path: file, imports, symbols, ...(tests ? { tests } : {}) }
  })
  return { files, builtAt: `2026-12-${String(1 + (index % 28)).padStart(2, "0")}T00:00:00.000Z` }
}

const QUERY_TEXTS = ["login", "Log", "cache", "UserRepo", "x", "zzz", "a", "ALP"]

function makeGraphify(index: number): unknown {
  const rnd = random(8000 + index)
  const ids = Array.from({ length: 4 + Math.floor(rnd() * 4) }, (_, i) => `n${i}`)
  const sources = [`src/${pick(rnd, FILE_NAMES)}`, `src/${pick(rnd, FILE_NAMES)}`, "../../outside.ts", "lib/Util/x.ts", `./lib/${pick(rnd, FILE_NAMES)}`]
  const nodes = ids.map((id, i) => {
    const node: Record<string, unknown> = { id, label: pick(rnd, NAMES), type: pick(rnd, ["function", "class", "module", "method", "variable"]), source_file: pick(rnd, sources) }
    if (rnd() < 0.5) node.source_location = `L${1 + i * 3}`
    if (rnd() < 0.3) node.line = 2 + i
    return node
  })
  const relations = ["imports", "calls", "tests", "contains", "defines", "weird", "uses", "tested_by"]
  const links = Array.from({ length: 5 + Math.floor(rnd() * 6) }, () => ({
    source: pick(rnd, ids),
    target: pick(rnd, ids),
    relation: pick(rnd, relations),
  }))
  return rnd() < 0.5 ? { nodes, links } : { graph: { nodes, edges: links } }
}

/** Serialises a store the same way the Rust test reads it back. */
function snapshot(store: GraphStore, queries: { texts: string[]; neighbors: { path: string; depth: number; limit: number }[]; paths: [string, string][]; important: number }) {
  return {
    nodeCount: store.nodeCount,
    edgeCount: store.edges,
    findSymbols: queries.texts.map((text) => ({ text, out: store.findSymbols(text, 20) })),
    neighbors: queries.neighbors.map((q) => ({ ...q, out: store.neighbors(q.path, q.depth, q.limit) })),
    paths: queries.paths.map(([from, to]) => ({ from, to, out: store.shortestPath(from, to) ?? null })),
    importantFiles: store.importantFiles(queries.important),
  }
}

async function main(): Promise<void> {
  const projects = []
  for (let index = 0; index < PROJECTS; index++) {
    const project = makeProject(index)
    const allPaths = project.files.map((file) => file.path)
    const rnd = random(9500 + index)
    const queries = {
      texts: [...QUERY_TEXTS.filter(() => rnd() < 0.5), pick(rnd, QUERY_TEXTS)],
      neighbors: Array.from({ length: 3 }, () => ({ path: pick(rnd, allPaths), depth: 1 + Math.floor(rnd() * 3), limit: 2 + Math.floor(rnd() * 15) })),
      paths: Array.from({ length: 4 }, () => [pick(rnd, allPaths), pick(rnd, allPaths)] as [string, string]),
      important: 1 + Math.floor(rnd() * 10),
    }
    const local = new LocalSymbolGraphProvider()
    local.load({ files: project.files, builtAt: project.builtAt })
    const localStatus = await local.status()
    const localStore = (local as unknown as { store: GraphStore }).store
    const graphify = index % 2 === 0 ? makeGraphify(index) : undefined
    const graphifyStore = graphify === undefined ? undefined : mapGraphifyGraph(graphify, "/work/root")
    projects.push({
      id: index,
      files: project.files,
      builtAt: project.builtAt,
      status: { available: localStatus.available, fresh: localStatus.fresh, nodeCount: localStatus.nodeCount, edgeCount: localStatus.edgeCount, message: localStatus.message },
      local: snapshot(localStore, queries),
      graphify: graphify === undefined ? null : { document: graphify, ...snapshot(graphifyStore!, queries) },
      queries,
    })
  }
  writeFileSync(OUT, JSON.stringify({ projects }, null, 1) + "\n")
}

await main()
