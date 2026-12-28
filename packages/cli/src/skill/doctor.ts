import { oneLine } from "../support/terminal"
import fs from "node:fs/promises"
import path from "node:path"

// A skill's name and description are sent with every session; its body loads only when the skill is used. This
// reads the SKILL.md files in the given folders and estimates that fixed cost. Nothing is run and nothing is sent.
const MAX_DEPTH = 4
const CHARS_PER_TOKEN = 4

export type SkillCost = {
  readonly name: string
  readonly description: string
  readonly tokens: number
  readonly file: string
  readonly warnings: readonly string[]
}

// Reads one field of the YAML frontmatter. Supports a plain value (optionally quoted) and folded or literal blocks.
export function frontmatterField(text: string, key: string): string | undefined {
  const block = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text)?.[1]
  if (!block) return undefined
  const lines = block.split(/\r?\n/)
  const index = lines.findIndex((line) => new RegExp(`^${key}:`).test(line))
  if (index < 0) return undefined
  const value = lines[index]!.slice(key.length + 1).trim()
  if (/^[>|][-+]?$/.test(value)) {
    const body: string[] = []
    for (const line of lines.slice(index + 1)) {
      if (line.trim() !== "" && !/^\s/.test(line)) break
      body.push(line.trim())
    }
    return body.join(" ").replace(/\s+/g, " ").trim()
  }
  return value.replace(/^(["'])(.*)\1$/, "$2").trim()
}

export function estimateTokens(name: string, description: string) {
  return Math.ceil((name.length + description.length) / CHARS_PER_TOKEN)
}

async function skillFiles(dir: string, depth = 0): Promise<string[]> {
  if (depth > MAX_DEPTH) return []
  const entries = await fs.readdir(dir, { withFileTypes: true }).catch(() => [])
  const found: string[] = []
  for (const entry of entries) {
    const file = path.join(dir, entry.name)
    // Symbolic links are skipped, so a skill folder cannot point the scan at files outside it.
    if (entry.isSymbolicLink()) continue
    if (entry.isFile() && entry.name === "SKILL.md") found.push(file)
    else if (entry.isDirectory()) found.push(...(await skillFiles(file, depth + 1)))
  }
  return found
}

export async function scanSkills(folders: readonly string[]): Promise<SkillCost[]> {
  const costs: SkillCost[] = []
  for (const folder of folders) {
    for (const file of await skillFiles(folder)) {
      const text = await fs.readFile(file, "utf8").catch(() => "")
      const name = frontmatterField(text, "name") || path.basename(path.dirname(file))
      const description = frontmatterField(text, "description") ?? ""
      const warnings: string[] = []
      if (!description) warnings.push("no description, so the model cannot tell when to use it")
      costs.push({ name, description, tokens: estimateTokens(name, description), file, warnings })
    }
  }
  return costs.sort((a, b) => b.tokens - a.tokens || a.name.localeCompare(b.name))
}

export function formatSkillCosts(costs: readonly SkillCost[]): string[] {
  if (!costs.length) return ["No skills found in the skill folders."]
  const total = costs.reduce((sum, item) => sum + item.tokens, 0)
  const lines = ["  tokens  skill", ...costs.map((item) => `  ${String(item.tokens).padStart(6)}  ${item.name}  (${item.file})`)]
  for (const item of costs) for (const warning of item.warnings) lines.push(`warning: ${item.name}: ${warning}`)
  lines.push(`${costs.length} skill(s), about ${total} tokens of name and description in every session.`)
  return lines.map(oneLine)
}
