import { programFile } from "@yukioshi/util/path-program"
// Adapted from YukiOshi Code main@d035f8d (proprietary; see LICENSE) for the 2.6.7 core module API.
import { spawnSync } from "node:child_process"
import { readFileSync, statSync } from "node:fs"
import path from "node:path"
import { internalGitArgs, internalGitEnvironment } from "../git-internal.js"

export const DEFAULT_TOKENS = 1024
export const MAX_FILES = 2000
const MAX_FILE_BYTES = 200_000
const MAX_TOTAL_BYTES = 20_000_000
const MAX_CACHE_ENTRIES = 32
const WORD = /[A-Za-z_$][\w$]{2,}/g

export interface Def {
  name: string
  kind: string
}

export interface Config {
  enabled?: boolean
  tokens?: number
}

const PATTERNS: Record<string, RegExp[]> = {
  js: [
    /^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?(function)\*?\s+([A-Za-z_$][\w$]*)/,
    /^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?(class|interface|enum)\s+([A-Za-z_$][\w$]*)/,
    /^\s*export\s+(type)\s+([A-Za-z_$][\w$]*)/,
    /^\s*export\s+(?:declare\s+)?(const|let|var)\s+([A-Za-z_$][\w$]*)/,
  ],
  py: [/^\s*(?:async\s+)?(def)\s+([A-Za-z_]\w*)/, /^\s*(class)\s+([A-Za-z_]\w*)/],
  go: [/^func\s+(?:\([^)]*\)\s*)?()([A-Za-z_]\w*)/, /^type\s+([A-Za-z_]\w*)\s+(struct|interface)/],
  rs: [/^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(fn|struct|enum|trait|type)\s+([A-Za-z_]\w*)/],
  java: [/^\s*(?:public|private|protected|static|final|abstract|\s)*(class|interface|enum|record)\s+([A-Za-z_]\w*)/],
}

const EXT: Record<string, string> = {
  ".ts": "js",
  ".tsx": "js",
  ".js": "js",
  ".jsx": "js",
  ".mjs": "js",
  ".cjs": "js",
  ".py": "py",
  ".go": "go",
  ".rs": "rs",
  ".java": "java",
  ".kt": "java",
}

export function definitions(file: string, text: string): Def[] {
  const patterns = PATTERNS[EXT[path.extname(file).toLowerCase()] ?? ""]
  if (!patterns) return []

  const out: Def[] = []
  const seen = new Set<string>()
  for (const line of text.split("\n")) {
    if (line.length > 300) continue
    for (const pattern of patterns) {
      const match = pattern.exec(line)
      if (!match) continue
      // Go type declarations capture name then kind; other patterns capture kind then name.
      const [first, second] = [match[1] ?? "", match[2] ?? ""]
      const [kind, name] = pattern === PATTERNS.go?.[1] ? [second, first] : [first || "func", second]
      if (name.length < 3 || seen.has(name)) break
      seen.add(name)
      out.push({ name, kind })
      break
    }
  }
  return out
}

export function listFiles(root: string, max = MAX_FILES): string[] {
  const limit = Number.isFinite(max) ? Math.max(0, Math.floor(max)) : MAX_FILES
  if (!root || limit === 0) return []

  const result = spawnSync(programFile("git"), internalGitArgs(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]), {
    env: internalGitEnvironment(),
    windowsHide: true,
    cwd: root,
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "ignore"],
    timeout: 10_000,
  })
  if (result.error || result.status !== 0) return []

  return result.stdout
    .toString()
    .split("\0")
    .filter((file) => file && EXT[path.extname(file).toLowerCase()])
    .sort()
    .slice(0, limit)
}

/** Rank files by PageRank over "file A mentions a symbol defined in file B". */
export function rank(files: { file: string; defs: Def[]; words: Set<string> }[]): string[] {
  const definers = new Map<string, string[]>()
  for (const file of files) {
    for (const definition of file.defs) {
      const entries = definers.get(definition.name) ?? []
      entries.push(file.file)
      definers.set(definition.name, entries)
    }
  }

  const edges = new Map<string, Map<string, number>>()
  for (const file of files) {
    const targets = new Map<string, number>()
    for (const word of file.words) {
      for (const target of definers.get(word) ?? []) {
        if (target === file.file) continue
        targets.set(target, (targets.get(target) ?? 0) + 1)
      }
    }
    edges.set(file.file, targets)
  }

  const count = files.length
  let score = new Map(files.map((file) => [file.file, count === 0 ? 0 : 1 / count]))
  for (let iteration = 0; iteration < 20; iteration++) {
    const next = new Map(files.map((file) => [file.file, count === 0 ? 0 : 0.15 / count]))
    for (const file of files) {
      const outgoing = edges.get(file.file) ?? new Map<string, number>()
      const total = [...outgoing.values()].reduce((sum, weight) => sum + weight, 0)
      if (total === 0) {
        for (const target of files) {
          next.set(target.file, (next.get(target.file) ?? 0) + (0.85 * (score.get(file.file) ?? 0)) / count)
        }
        continue
      }
      for (const [target, weight] of outgoing) {
        next.set(target, (next.get(target) ?? 0) + (0.85 * (score.get(file.file) ?? 0) * weight) / total)
      }
    }
    score = next
  }

  return files
    .map((file) => file.file)
    .sort((a, b) => {
      const difference = (score.get(b) ?? 0) - (score.get(a) ?? 0)
      return difference || (a < b ? -1 : a > b ? 1 : 0)
    })
}

export const estimateTokens = (text: string): number => Math.ceil(text.length / 4)

export function render(ranked: { file: string; defs: Def[] }[], tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return ""
  const budget = Math.floor(tokens)
  const header = "Repo map (key files and definitions, most referenced first; may be stale, re-read files before editing):\n"
  if (estimateTokens(header) > budget) return ""

  let out = header
  for (const file of ranked) {
    if (file.defs.length === 0) continue
    const lines = [`${file.file}:`, ...file.defs.map((definition) => `  ${definition.kind} ${definition.name}`)]
    const block = `${lines.join("\n")}\n`
    if (estimateTokens(out + block) <= budget) {
      out += block
      continue
    }

    let partial = ""
    for (const line of lines) {
      const candidate = `${partial}${line}\n`
      if (estimateTokens(out + candidate) > budget) break
      partial = candidate
    }
    if (partial.includes("\n  ")) out += partial
  }
  return out === header ? "" : out
}

interface FileInfo {
  file: string
  size: number
  mtime: number
  ctime: number
}

const cache = new Map<string, { signature: string; text: string }>()

export function build(root: string, tokens = DEFAULT_TOKENS, maxFiles = MAX_FILES): string {
  const budget = Number.isFinite(tokens) ? Math.max(0, Math.floor(tokens)) : DEFAULT_TOKENS
  const limit = Number.isFinite(maxFiles) ? Math.max(0, Math.floor(maxFiles)) : MAX_FILES
  const files = listFiles(root, limit)
  const info: FileInfo[] = []
  let totalBytes = 0
  for (const file of files) {
    try {
      const stat = statSync(path.join(root, file))
      if (!stat.isFile() || stat.size > MAX_FILE_BYTES || totalBytes + stat.size > MAX_TOTAL_BYTES) continue
      totalBytes += stat.size
      info.push({ file, size: stat.size, mtime: stat.mtimeMs, ctime: stat.ctimeMs })
    } catch {
      // Files can disappear between git listing and stat while an editor is changing the tree.
    }
  }

  const signature = `${budget}|${limit}|${info.map((file) => `${file.file}:${file.size}:${file.mtime}:${file.ctime}`).join("|")}`
  const hit = cache.get(root)
  if (hit?.signature === signature) return hit.text

  const records = info.flatMap((file) => {
    try {
      const text = readFileSync(path.join(root, file.file), "utf8")
      return [{ file: file.file, defs: definitions(file.file, text), words: new Set(text.match(WORD) ?? []) }]
    } catch {
      // The file may be removed or replaced after stat; omit that one file from this map.
      return []
    }
  })
  const order = rank(records)
  const byFile = new Map(records.map((file) => [file.file, file]))
  const text = render(order.flatMap((file) => (byFile.has(file) ? [byFile.get(file)!] : [])), budget)
  cache.set(root, { signature, text })
  if (cache.size > MAX_CACHE_ENTRIES) cache.delete(cache.keys().next().value!)
  return text
}

/** The system-prompt text for a config, or undefined when the map is off. */
export function systemText(root: string, config: Config | undefined): string | undefined {
  if (config?.enabled !== true) return undefined
  const tokens = Number.isFinite(config.tokens) && config.tokens! > 0 ? config.tokens! : DEFAULT_TOKENS
  const text = build(root, tokens)
  return text || undefined
}

export * as SessionRepoMap from "./repo-map.js"
