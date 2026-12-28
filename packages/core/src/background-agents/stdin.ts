import readline from "node:readline"
import { Effect } from "effect"
import type { Event } from "@yukioshi/agents"
import { parseRequest } from "./request.js"
import { run, type RunContext } from "./run.js"

/** Writes one line out, as a whole, so that lines of concurrent answers never mix. */
export type Write = (line: string) => void

const toStdout: Write = (line) => {
  process.stdout.write(`${line}\n`)
}

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

type Settled<A> = { readonly ok: true; readonly value: A } | { readonly ok: false; readonly error: string }

function settle<A>(effect: Effect.Effect<A, Error>): Promise<Settled<A>> {
  return Effect.runPromise(
    effect.pipe(
      Effect.map((value): Settled<A> => ({ ok: true, value })),
      Effect.catch((error) => Effect.succeed<Settled<A>>({ ok: false, error: error.message })),
    ),
  )
}

/**
 * Reads one JSON request per line and answers each with one JSON line that repeats its id. A bad
 * line gets an error answer and the loop goes on. Events requested with "events" are written as
 * they come, until the input ends.
 */
export async function runStdin(
  context: RunContext,
  input: AsyncIterable<string> = readline.createInterface({ input: process.stdin, crlfDelay: Infinity }),
  write: Write = toStdout,
): Promise<void> {
  const streams = new AbortController()
  const pending: Promise<void>[] = []
  for await (const line of input) {
    if (line.trim() === "") continue
    pending.push(
      answerLine(context, line, streams.signal, write).catch((error: unknown) =>
        emit(write, { id: null, ok: false, error: errorText(error) }),
      ),
    )
  }
  streams.abort()
  await Promise.allSettled(pending)
}

function emit(write: Write, value: unknown) {
  write(JSON.stringify(value))
}

async function answerLine(context: RunContext, line: string, signal: AbortSignal, write: Write): Promise<void> {
  let parsed: unknown
  try {
    parsed = JSON.parse(line)
  } catch (error) {
    emit(write, { id: null, ok: false, error: `Invalid JSON: ${errorText(error)}` })
    return
  }
  const { id = null, ...body } = typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>) : {}
  const checked = await settle(parseRequest(body))
  if (!checked.ok) return emit(write, { id, ok: false, error: checked.error })
  if (checked.value.action === "events") return streamEvents(context, id, checked.value, signal, write)
  const outcome = await settle(run(context, checked.value))
  if (!outcome.ok) return emit(write, { id, ok: false, error: outcome.error })
  emit(write, { id, ok: true, result: outcome.value })
}

async function streamEvents(
  context: RunContext,
  id: unknown,
  request: { readonly jobs?: readonly string[]; readonly after?: number },
  signal: AbortSignal,
  write: Write,
): Promise<void> {
  try {
    const jobs = request.jobs ? [...request.jobs] : undefined
    for await (const event of context.client.events({ after: request.after, jobs, signal })) {
      emit(write, { id, event: event satisfies Event })
    }
  } catch (error) {
    if (!signal.aborted) emit(write, { id, ok: false, error: errorText(error) })
  }
}
