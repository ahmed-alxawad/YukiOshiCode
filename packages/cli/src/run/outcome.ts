// How a `yukioshi run` ended, as an exit code that scripts can rely on, plus the helpers for --output-schema.

import path from "node:path"
import { readFile } from "node:fs/promises"
import type { Goal } from "@yukioshi/schema/goal"
import { schemaViolation } from "./schema"

export const EXIT = {
  /** Finished, and the answer (with --output-schema) matches the schema. */
  ok: 0,
  /** An error: the model or provider failed, or the answer did not match --output-schema. */
  error: 1,
  /** A goal stopped because it needs you: the reviewer said it is blocked on a decision, access or a manual step. */
  goalBlocked: 3,
  /** A goal paused after using all its rounds (goal.max_rounds); `/goal resume` continues it. */
  goalRounds: 4,
  /** Stopped at --max-turns. */
  maxTurns: 5,
  /** Stopped at --max-cost. */
  maxCost: 6,
  /** Stopped at --timeout. */
  timeout: 7,
} as const

/** The exit code for a goal that paused during this run (updated since `since`), or undefined. */
export function goalExitCode(
  goal: Pick<Goal.State, "status" | "pause" | "updatedAt"> | null | undefined,
  since: number,
): number | undefined {
  if (!goal || goal.status !== "paused" || goal.updatedAt < since) return undefined
  if (goal.pause === "rounds") return EXIT.goalRounds
  if (goal.pause === "blocked" || goal.pause === "refused") return EXIT.goalBlocked
  return undefined
}

const MAX_SCHEMA_SIZE = 65_536
const MAX_SCHEMA_DEPTH = 32

function validateSchemaSecurity(value: unknown, depth = 0): void {
  if (depth > MAX_SCHEMA_DEPTH) throw new Error("--output-schema exceeds maximum nesting depth")
  if (!value || typeof value !== "object") return
  if (Array.isArray(value)) {
    for (const item of value) validateSchemaSecurity(item, depth + 1)
    return
  }
  for (const [key, val] of Object.entries(value as Record<string, unknown>)) {
    if (key === "$ref" && typeof val === "string") {
      const ref = val.trim()
      if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(ref) || ref.startsWith("//"))
        throw new Error(`--output-schema must not contain remote or external $ref references ("${ref}")`)
    }
    validateSchemaSecurity(val, depth + 1)
  }
}

/** Reads --output-schema: inline JSON when the value starts with "{", otherwise a file. */
export async function readOutputSchema(value: string, cwd = process.cwd()): Promise<Record<string, unknown>> {
  const inline = value.trim().startsWith("{")
  const text = inline
    ? value
    : await readFile(path.resolve(cwd, value), "utf8").catch(() => {
        throw new Error(`Cannot read the --output-schema file ${value}`)
      })
  if (Buffer.byteLength(text, "utf8") > MAX_SCHEMA_SIZE) throw new Error("--output-schema is too large (maximum 64 KB)")
  let schema: unknown
  try {
    schema = JSON.parse(text)
  } catch {
    throw new Error(inline ? "--output-schema is not valid JSON" : `--output-schema file ${value} is not valid JSON`)
  }
  if (!schema || typeof schema !== "object" || Array.isArray(schema))
    throw new Error("--output-schema must be a JSON Schema object")
  validateSchemaSecurity(schema)
  return schema as Record<string, unknown>
}

export function dollars(value: number) {
  return `$${value.toFixed(value < 1 ? 4 : 2)}`
}

/** The instruction added to the prompt, so the model answers with JSON only. */
export function schemaInstruction(schema: Record<string, unknown>) {
  return `\n\nReply with only one JSON value that matches this JSON Schema, with no other text:\n${JSON.stringify(schema)}`
}

/**
 * Parses the final answer as JSON and checks it against the schema. Returns the value, or the reason it is wrong.
 * A single fenced code block around the JSON is accepted.
 */
export function checkAnswer(
  schema: Record<string, unknown>,
  answer: string,
): { value: unknown } | { problem: string } {
  const fenced = /^```(?:json)?\s*\n([\s\S]*?)\n```$/.exec(answer.trim())
  let value: unknown
  try {
    value = JSON.parse(fenced ? fenced[1]! : answer.trim())
  } catch {
    return { problem: "The model did not give an answer matching --output-schema." }
  }
  const problem = schemaViolation(schema, value)
  if (problem) return { problem: `The model's answer does not match --output-schema: ${problem}.` }
  return { value }
}
