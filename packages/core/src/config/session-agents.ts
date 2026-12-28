export * as ConfigSessionAgents from "./session-agents.js"

import path from "path"
import { existsSync, readFileSync, statSync } from "fs"
import { isRecord } from "@yukioshi/util/record"
import { ConfigAgentDefinition } from "./agent-definition.js"

// Agents for one run: `yukioshi run --agents <json or file>`. The CLI checks the value with parseSessionAgents and
// hands the checked JSON to the run's own server in YUKIOSHI_SESSION_AGENTS. Each entry needs a "prompt" (the system
// prompt); the rest is the same field set as a markdown agent.

export const MAX_BYTES = 64 * 1024

/** Reads `--agents` (inline JSON or a file path), checks it, and returns the JSON text to pass on. Throws a readable error. */
export function parseSessionAgents(value: string, cwd = process.cwd()): string {
  let text = value.trim()
  if (!text.startsWith("{")) {
    const file = path.resolve(cwd, text)
    if (!existsSync(file) || !statSync(file).isFile())
      throw new Error(`--agents: "${value}" is neither a JSON object nor a readable file`)
    if (statSync(file).size > MAX_BYTES) throw new Error(`--agents: ${file} is larger than 64 KB`)
    text = readFileSync(file, "utf8")
  }
  if (Buffer.byteLength(text) > MAX_BYTES) throw new Error("--agents: JSON is larger than 64 KB")
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch (error) {
    throw new Error(`--agents: invalid JSON (${error instanceof Error ? error.message : String(error)})`)
  }
  if (!isRecord(parsed)) throw new Error("--agents: expected a JSON object mapping agent names to definitions")
  for (const { name, outcome } of sessionAgentOutcomes(parsed)) {
    if (outcome._tag === "Rejected") throw new Error(`--agents: agent "${name}" is not valid: ${outcome.reason}`)
  }
  return JSON.stringify(parsed)
}

/** Each session agent with its outcome. A missing or empty "prompt" is rejected with the same wording as the CLI. */
export function sessionAgentOutcomes(parsed: Record<string, unknown>) {
  return Object.entries(parsed).map(([name, value]) => {
    if (!isRecord(value)) return { name, outcome: { _tag: "Rejected" as const, reason: "must be an object" } }
    const { prompt, ...data } = value
    if (typeof prompt !== "string" || !prompt.trim())
      return { name, outcome: { _tag: "Rejected" as const, reason: 'needs a non-empty "prompt" (the system prompt)' } }
    return {
      name,
      outcome: ConfigAgentDefinition.fromFields({ name, data, body: prompt.trim() }),
    }
  })
}
