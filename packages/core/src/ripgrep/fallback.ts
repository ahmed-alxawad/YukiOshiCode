export * as RipgrepFallback from "./fallback.js"

// The built-in search used when no ripgrep binary can be found or installed, as in the fork. Local files only,
// with limits so it can never hang or exhaust memory.

import type { Dirent } from "node:fs"
import fs from "node:fs/promises"
import path from "node:path"
import ignore from "ignore"
import { Glob } from "@yukioshi/util/glob"
import { TextBoundary } from "@yukioshi/util/text-boundary"

const MAX_FILE_BYTES = 2 * 1024 * 1024
const MAX_MILLIS = 15_000
const MAX_FILES = 200_000
const MAX_SUBMATCHES = 100
const MAX_LINE_CHARS = 2_000

export interface ListInput {
  readonly cwd: string
  readonly pattern: string
  readonly limit: number
  readonly exclude?: readonly string[]
  readonly hidden?: boolean
  readonly follow?: boolean
  readonly signal?: AbortSignal
}

export interface GrepInput {
  readonly cwd: string
  readonly pattern: string
  readonly file?: string
  readonly include?: string
  readonly literal?: boolean
  readonly caseSensitive?: boolean
  readonly limit: number
  readonly signal?: AbortSignal
}

export interface Match {
  readonly path: string
  readonly line: number
  readonly offset: number
  readonly text: string
  readonly submatches: { text: string; start: number; end: number }[]
}

// As rg's --glob: a pattern without a slash matches the file name anywhere.
const matchesGlob = (pattern: string, relative: string) => {
  if (pattern === "*" || pattern === "**/*") return true
  if (!pattern.includes("/")) return Glob.match(pattern, path.posix.basename(relative))
  return Glob.match(pattern.replace(/^\//, ""), relative)
}

type Scope = { readonly base: string; readonly rules: ReturnType<typeof ignore> }

const readScope = async (directory: string, base: string): Promise<Scope> => {
  const rules = ignore()
  for (const name of [".gitignore", ".ignore"]) {
    const content = await fs.readFile(path.join(directory, name), "utf8").catch(() => "")
    rules.add(content)
  }
  return { base, rules }
}

const isIgnored = (scopes: readonly Scope[], relative: string, directory: boolean) =>
  scopes.some((scope) => {
    const local = relative.slice(scope.base.length)
    return scope.rules.ignores(directory ? local + "/" : local)
  })

const isInside = (root: string, target: string) => {
  const relative = path.relative(root, target)
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
}

async function* walk(input: {
  cwd: string
  hidden?: boolean
  follow?: boolean
  signal?: AbortSignal
}): AsyncGenerator<{ relative: string; full: string }> {
  const root = await fs.realpath(input.cwd).catch(() => input.cwd)
  const deadline = Date.now() + MAX_MILLIS
  const stopped = () => input.signal?.aborted || Date.now() > deadline
  let seen = 0

  async function* visit(directory: string, scopes: readonly Scope[]): AsyncGenerator<{ relative: string; full: string }> {
    const entries: Dirent[] = await fs.readdir(directory, { withFileTypes: true }).catch(() => [])
    for (const entry of entries) {
      if (stopped() || ++seen > MAX_FILES) return
      if (entry.name === ".git") continue
      if (!input.hidden && entry.name.startsWith(".")) continue
      const full = path.join(directory, entry.name)
      const relative = path.relative(input.cwd, full).replaceAll(path.sep, "/")
      const linked = entry.isSymbolicLink()
      if (linked && !input.follow) continue
      // A followed link never leaves the searched directory.
      const real = linked ? await fs.realpath(full).catch(() => undefined) : full
      if (!real || (linked && !isInside(root, real))) continue
      const stat = linked ? await fs.stat(real).catch(() => undefined) : entry
      if (!stat) continue
      if (stat.isDirectory()) {
        // A link to one of its own parents would loop.
        if (linked && isInside(real, await fs.realpath(directory))) continue
        if (isIgnored(scopes, relative, true)) continue
        yield* visit(full, [...scopes, await readScope(full, relative + "/")])
        continue
      }
      if (stat.isFile() && !isIgnored(scopes, relative, false)) yield { relative, full }
    }
  }

  yield* visit(input.cwd, [await readScope(input.cwd, "")])
}

/** Files matching `pattern`, for both glob and find. */
export async function list(input: ListInput) {
  const found: string[] = []
  for await (const { relative } of walk(input)) {
    if (!matchesGlob(input.pattern, relative)) continue
    if (input.exclude?.some((pattern) => matchesGlob(pattern, relative))) continue
    found.push(relative)
    if (found.length >= input.limit) break
  }
  return found
}

/** The pattern as a JavaScript regular expression; throws a `SyntaxError` when it is not one. */
export function expression(input: Pick<GrepInput, "pattern" | "literal" | "caseSensitive">) {
  const source = input.literal ? input.pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") : input.pattern
  return new RegExp(source, input.caseSensitive === false ? "gi" : "g")
}

async function searchFile(regex: RegExp, relative: string, full: string, matches: Match[], input: GrepInput) {
  const stat = await fs.stat(full).catch(() => undefined)
  if (!stat?.isFile() || stat.size > MAX_FILE_BYTES) return
  const content = await fs.readFile(full).catch(() => undefined)
  if (!content || content.subarray(0, 8192).includes(0)) return
  let offset = 0
  for (const [index, line] of content.toString("utf8").split("\n").entries()) {
    if (input.signal?.aborted || matches.length >= input.limit) return
    const text = line.endsWith("\r") ? line.slice(0, -1) : line
    const submatches = Array.from(text.matchAll(regex).take(MAX_SUBMATCHES), (match) => ({
      text: match[0],
      start: Buffer.byteLength(text.slice(0, match.index)),
      end: Buffer.byteLength(text.slice(0, match.index + match[0].length)),
    }))
    if (submatches.length)
      matches.push({
        path: relative,
        line: index + 1,
        offset,
        text: text.length > MAX_LINE_CHARS ? TextBoundary.head(text, MAX_LINE_CHARS) + "..." : text,
        submatches,
      })
    offset += Buffer.byteLength(line) + 1
  }
}

export async function grep(input: GrepInput, regex: RegExp) {
  const matches: Match[] = []
  if (input.file) {
    const full = path.resolve(input.cwd, input.file)
    const real = await fs.realpath(full).catch(() => undefined)
    const root = await fs.realpath(input.cwd).catch(() => input.cwd)
    if (real && isInside(root, real))
      await searchFile(regex, path.relative(input.cwd, full).replaceAll(path.sep, "/"), real, matches, input)
    return matches
  }
  for await (const { relative, full } of walk({ cwd: input.cwd, hidden: true, signal: input.signal })) {
    if (matches.length >= input.limit) break
    if (input.include && !matchesGlob(input.include, relative)) continue
    await searchFile(regex, relative, full, matches, input)
  }
  return matches
}
