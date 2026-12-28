// Prompts for `run --input-format stream-json` and `yukioshi batch`: one JSON object per line, each one a turn.
// A line carries only its prompt. Flags, permissions and the directory come from the command, never from a line,
// and a line is sent as plain text: a leading "/" is not read as a slash command.

import { createInterface } from "node:readline"
import type { Readable } from "node:stream"
import { EXIT } from "./outcome"

/** A stream or batch interrupted by SIGINT: the code a shell gives Ctrl+C. No further prompt starts. */
export const INTERRUPTED_EXIT = 130

/** The largest line accepted, in bytes. A longer line is refused before it is parsed. */
export const PROMPT_LINE_MAX_BYTES = 64 * 1024

/** Most prompts one batch file may hold, and the largest file, in bytes. */
export const BATCH_MAX_PROMPTS = 10_000
export const BATCH_MAX_BYTES = 16 * 1024 * 1024

export class PromptLineError extends Error {
  constructor(
    readonly line: number,
    message: string,
  ) {
    super(`line ${line}: ${message}`)
    this.name = "PromptLineError"
  }
}

/** The prompt on one line, or undefined for a blank line. Throws a PromptLineError naming the line otherwise. */
export function parsePromptLine(text: string, line: number): string | undefined {
  if (Buffer.byteLength(text, "utf8") > PROMPT_LINE_MAX_BYTES)
    throw new PromptLineError(line, `longer than ${PROMPT_LINE_MAX_BYTES / 1024} KB`)
  if (text.trim() === "") return undefined
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch {
    throw new PromptLineError(line, "not valid JSON")
  }
  const keys = value !== null && typeof value === "object" && !Array.isArray(value) ? Object.keys(value) : undefined
  if (!keys || keys.length !== 1 || keys[0] !== "prompt")
    throw new PromptLineError(line, 'each line must be a JSON object with only a "prompt" key')
  const prompt = (value as { prompt: unknown }).prompt
  if (typeof prompt !== "string" || prompt.trim() === "")
    throw new PromptLineError(line, '"prompt" must be a non-empty string')
  return prompt
}

/** Every prompt of a whole batch file, in order. Nothing is returned unless every line is valid. */
export function parsePromptFile(text: string): string[] {
  if (Buffer.byteLength(text, "utf8") > BATCH_MAX_BYTES) throw new Error("the batch file is larger than 16 MB")
  const prompts: string[] = []
  const lines = text.split(/\r?\n/)
  lines.forEach((line, index) => {
    const prompt = parsePromptLine(line, index + 1)
    if (prompt === undefined) return
    if (prompts.length === BATCH_MAX_PROMPTS) throw new PromptLineError(index + 1, `a batch holds at most ${BATCH_MAX_PROMPTS} prompts`)
    prompts.push(prompt)
  })
  return prompts
}

/**
 * The prompts of a stream, one per line as the lines arrive. A bad line throws its PromptLineError when it is
 * reached, so the prompts before it have run and the bad one has not. Ends when the input ends or `signal` aborts.
 */
export async function* readPromptLines(input: Readable, signal: AbortSignal): AsyncGenerator<string> {
  const lines = createInterface({ input, crlfDelay: Infinity })
  const stop = () => lines.close()
  signal.addEventListener("abort", stop, { once: true })
  let number = 0
  try {
    for await (const text of lines) {
      number++
      if (signal.aborted) return
      const prompt = parsePromptLine(text, number)
      if (prompt !== undefined) yield prompt
    }
  } finally {
    signal.removeEventListener("abort", stop)
    lines.close()
  }
}

export type PromptResult = { exitCode: number; cost: number }

/**
 * Runs the prompts one after another, each through `runOne`, which is one run of its own. Stops at the spending
 * limit (exit code 6) and when interrupted (exit code 130), and starts no prompt after either. A prompt that
 * fails, or stops at its own --max-turns or --timeout, does not stop the rest; the first such exit code is kept.
 */
export async function runPrompts(input: {
  prompts: AsyncIterable<string> | Iterable<string>
  signal: AbortSignal
  maxCost?: number
  runOne: (prompt: string, budget: { maxCost?: number }) => Promise<PromptResult>
}): Promise<number> {
  let spent = 0
  let worst = 0
  for await (const prompt of input.prompts) {
    if (input.signal.aborted) return INTERRUPTED_EXIT
    // Spent is below the limit here, so what is left is positive.
    const result = await input.runOne(prompt, {
      maxCost: input.maxCost === undefined ? undefined : input.maxCost - spent,
    })
    if (input.signal.aborted) return INTERRUPTED_EXIT
    spent += result.cost
    if (result.exitCode === EXIT.maxCost || (input.maxCost !== undefined && spent >= input.maxCost)) return EXIT.maxCost
    if (worst === 0) worst = result.exitCode
  }
  return worst
}
