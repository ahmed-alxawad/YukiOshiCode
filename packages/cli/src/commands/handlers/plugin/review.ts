import { mkdtemp, readFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { createInterface } from "node:readline/promises"
import { Npm } from "@yukioshi/util/npm"

export type Manifest = Readonly<Record<string, unknown>>

/** Top-level package.json fields that describe the package for people and never change what it runs. */
const descriptive = new Set([
  "name",
  "version",
  "description",
  "keywords",
  "author",
  "contributors",
  "license",
  "homepage",
  "bugs",
  "repository",
  "readme",
  "files",
  "funding",
])

/** The fields that decide what a plugin can run, load or depend on. Shown in full when they change. */
const declared = ["main", "module", "types", "exports", "bin", "bundledDependencies"]
const dependencyLabels: Record<string, string> = {
  dependencies: "dependency",
  optionalDependencies: "optional dependency",
  peerDependencies: "peer dependency",
}
const dependencyFields = Object.keys(dependencyLabels)

const clip = (value: unknown, length = 160) => {
  const text = typeof value === "string" ? value : JSON.stringify(value)
  return text.length > length ? `${text.slice(0, length - 3)}...` : text
}

function diffMap(label: string, before: unknown, after: unknown): string[] {
  const a = (before ?? {}) as Record<string, unknown>
  const b = (after ?? {}) as Record<string, unknown>
  const lines: string[] = []
  for (const key of Object.keys(b).sort()) {
    if (!(key in a)) lines.push(`  + ${label} ${key}: ${clip(b[key])}`)
    else if (JSON.stringify(a[key]) !== JSON.stringify(b[key]))
      lines.push(`  ~ ${label} ${key}: ${clip(a[key])} -> ${clip(b[key])}`)
  }
  for (const key of Object.keys(a).sort()) if (!(key in b)) lines.push(`  - ${label} ${key}`)
  return lines
}

/**
 * What changed in what the new version declares, against the installed one (or, when nothing is installed to compare,
 * the declarations of the new version). Lines are plain text for the user to read before a yes.
 */
export function describeChange(installed: Manifest | undefined, next: Manifest): string[] {
  const lines: string[] = []
  if (!installed) lines.push("  (no installed package.json to compare; these are the new version's declarations)")
  const before = installed ?? {}
  for (const field of declared) {
    const changed = JSON.stringify(before[field]) !== JSON.stringify(next[field])
    if (!changed) continue
    if (next[field] === undefined) lines.push(`  - ${field}`)
    else
      lines.push(
        `  ${before[field] === undefined ? "+" : "~"} ${field}: ${clip(before[field] ?? null, 200)} -> ${clip(next[field], 200)}`,
      )
  }
  for (const [field, label] of Object.entries(dependencyLabels))
    lines.push(...diffMap(label, before[field], next[field]))
  lines.push(...diffMap("script", before.scripts, next.scripts))
  lines.push(...diffMap("engine", before.engines, next.engines))
  const others = new Set([...Object.keys(before), ...Object.keys(next)])
  const handled = new Set([...declared, ...dependencyFields, "scripts", "engines"])
  for (const key of [...others].sort()) {
    if (descriptive.has(key) || handled.has(key)) continue
    if (JSON.stringify(before[key]) === JSON.stringify(next[key])) continue
    // Anything else the package declares (hooks, permissions, tool or plugin manifests) is shown as it reads now.
    lines.push(`  ${before[key] === undefined ? "+" : "~"} ${key}: ${clip(next[key] ?? null, 200)}`)
  }
  return lines.length
    ? lines
    : ["  No change in declared entry points, dependencies, scripts, engines or other declarations."]
}

export interface Review {
  readonly version?: string
  readonly lines: readonly string[]
}

/**
 * Reads the new version of `spec` into a private staging folder without running any of its lifecycle scripts, and
 * compares its package.json with the installed one at `installedDirectory`. Throws when nothing can be read.
 */
export async function reviewPackage(
  spec: string,
  installedDirectory: string | undefined,
  options: Record<string, unknown>,
): Promise<Review> {
  const staging = await mkdtemp(path.join(tmpdir(), "yukioshi-review-"))
  try {
    const next = await Npm.extractForReview(spec, path.join(staging, "package"), options)
    let installed: Manifest | undefined
    if (installedDirectory) {
      try {
        installed = JSON.parse(await readFile(path.join(installedDirectory, "package.json"), "utf8")) as Manifest
      } catch {
        installed = undefined
      }
    }
    return {
      version: typeof next.version === "string" ? next.version : undefined,
      lines: describeChange(installed, next),
    }
  } finally {
    await rm(staging, { recursive: true, force: true })
  }
}

/** Whether the process can ask the user something: a terminal on both stdin and stdout. */
export function canAsk(): boolean {
  return Boolean(process.stdin.isTTY && process.stdout.isTTY)
}

export async function confirm(question: string): Promise<boolean> {
  const rl = createInterface({ input: process.stdin, output: process.stdout })
  try {
    return /^y(es)?$/i.test((await rl.question(question)).trim())
  } finally {
    rl.close()
  }
}
