export * as InstructionRules from "./instruction-rules.js"

import { ConfigMarkdown } from "./config/markdown.js"
import { ConfigUntrusted } from "./config/untrusted.js"

// A rule file is guidance for the files it names, so it stays small: a few patterns, each of bounded length.
const MAX_PATTERNS = 32
const MAX_PATTERN_LENGTH = 256

export interface Rule {
  readonly patterns: ReadonlyArray<Glob>
  readonly body: string
}

export interface Glob {
  /** Whether a path, given with `/` separators, matches the whole glob. */
  readonly test: (file: string) => boolean
}

/**
 * Reads a rule file's front matter `paths` (a list of globs, or one glob) and its body. A file without usable patterns is
 * not a rule: it is never injected, because it names no file to be loaded for.
 */
export function parse(content: string): Rule | undefined {
  const parsed = ConfigMarkdown.parseOption(content)
  if (!parsed) return undefined
  const value: unknown = parsed.data.paths
  const items = typeof value === "string" ? [value] : Array.isArray(value) ? value : []
  // Same rule as the config files: a pattern that leaves the project folder (absolute, `~`, or `..`) is dropped.
  const patterns = items
    .filter((item): item is string => ConfigUntrusted.insideProject(item) && item.length <= MAX_PATTERN_LENGTH)
    .slice(0, MAX_PATTERNS)
  if (patterns.length === 0) return undefined
  return { patterns: patterns.map((pattern) => compile(pattern)), body: parsed.content.trim() }
}

/** Whether a file, given as a path relative to the project (or absolute outside it, with `/` separators), matches a rule. */
export function matches(rule: Rule, file: string) {
  return rule.patterns.some((pattern) => pattern.test(file))
}

type Token =
  | { readonly kind: "char"; readonly char: string }
  // `?`: one character inside a folder name.
  | { readonly kind: "one" }
  // `*`: any run of characters inside a folder name.
  | { readonly kind: "star" }
  // `**`: any run of characters, folder separators included.
  | { readonly kind: "any" }
  // First half of `**\/`: may be skipped, which leaves no folder at all, or enters the folders below.
  | { readonly kind: "opt" }
  // Second half of `**\/`: any characters, ending at a separator (which is consumed and leaves the group).
  | { readonly kind: "folders" }

/**
 * Compiles a glob. `*` and `?` stay within one path segment, `**` crosses segments, and `**\/` also matches no segment
 * at all, so `src/**\/*.ts` matches `src/a.ts`.
 *
 * Not a regular expression: a pattern comes from a project file, and nested wildcards make a backtracking regex take
 * exponential time on a long path. This matcher steps through the path once per token, so its cost is bounded by
 * pattern length times path length.
 */
export function compile(pattern: string): Glob {
  const fold = process.platform === "win32"
  const text = pattern.replaceAll("\\", "/").replace(/^\.\//, "")
  const tokens: Token[] = []
  for (let index = 0; index < text.length; ) {
    if (text.startsWith("**/", index)) {
      tokens.push({ kind: "opt" }, { kind: "folders" })
      index += 3
    } else if (text.startsWith("**", index)) {
      tokens.push({ kind: "any" })
      index += 2
    } else if (text[index] === "*") {
      tokens.push({ kind: "star" })
      index += 1
    } else if (text[index] === "?") {
      tokens.push({ kind: "one" })
      index += 1
    } else {
      const char = text[index]!
      tokens.push({ kind: "char", char: fold ? char.toLowerCase() : char })
      index += 1
    }
  }
  return { test: (file) => run(tokens, fold ? file.toLowerCase() : file) }
}

/** Runs the token list over the path, tracking every token position the path can have reached so far. */
function run(tokens: readonly Token[], file: string) {
  const last = tokens.length
  let reached: boolean[] = Array<boolean>(last + 1).fill(false)
  // Moves past the tokens that can match nothing (`*`, `**`, and the skip of `**\/`), in one forward pass.
  const settle = (states: boolean[]) => {
    for (let index = 0; index < last; index++) {
      if (!states[index]) continue
      const kind = tokens[index]!.kind
      if (kind === "star" || kind === "any") states[index + 1] = true
      if (kind === "opt") {
        states[index + 1] = true
        states[index + 2] = true
      }
    }
    return states
  }
  reached[0] = true
  settle(reached)
  // Code units, as the pattern is read: a character outside the basic plane is two units on both sides.
  for (let position = 0; position < file.length; position++) {
    const char = file[position]!
    const next = Array<boolean>(last + 1).fill(false)
    for (let index = 0; index < last; index++) {
      if (!reached[index]) continue
      const token = tokens[index]!
      if (token.kind === "char") {
        if (token.char === char) next[index + 1] = true
      } else if (token.kind === "one") {
        if (char !== "/") next[index + 1] = true
      } else if (token.kind === "star") {
        if (char !== "/") next[index] = true
      } else if (token.kind === "any") {
        next[index] = true
      } else if (token.kind === "folders") {
        // The folders go on, or a separator ends them.
        next[index] = true
        if (char === "/") next[index + 1] = true
      }
    }
    reached = settle(next)
  }
  return reached[last] === true
}
