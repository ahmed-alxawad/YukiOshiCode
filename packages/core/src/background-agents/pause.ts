// Pause for the background agents: the user stops new work, and the jobs already running finish. The state is one small
// file in the user's data folder. Only `yukioshi jobs pause` and `yukioshi jobs unpause` (in a terminal) write it; the
// model's tool has no word for either, so it can pause nothing it is not asked to and resume nothing the user paused.
// A file that cannot be read counts as paused: a damaged file must never start new work by accident.
import { mkdir, readFile, rename, writeFile } from "node:fs/promises"
import { join } from "node:path"
import type { AgentsClient } from "@yukioshi/agents"

export interface PauseState {
  readonly paused: boolean
  /** When the pause began, as an ISO time. Absent when not paused. */
  readonly since?: string
}

export const NOT_PAUSED: PauseState = { paused: false }
/** What a damaged or unreadable state file means: paused, with no known start. */
const BROKEN: PauseState = { paused: true }

export const PAUSE_FILE = "agents-pause.json"

/** The actions that start new work or send more to a job. Refused while paused. */
export const NEW_WORK: ReadonlySet<string> = new Set(["start", "send", "resume"])

export function pauseFileOf(dataDir: string): string {
  return join(dataDir, PAUSE_FILE)
}

/** The state in the data folder. A missing file means not paused; a file that cannot be read means paused. */
export async function readPause(dataDir: string): Promise<PauseState> {
  let text: string
  try {
    text = await readFile(pauseFileOf(dataDir), "utf8")
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT" ? NOT_PAUSED : BROKEN
  }
  try {
    const value = JSON.parse(text) as { paused?: unknown; since?: unknown }
    if (typeof value?.paused !== "boolean") return BROKEN
    if (!value.paused) return NOT_PAUSED
    return typeof value.since === "string" ? { paused: true, since: value.since } : BROKEN
  } catch {
    return BROKEN
  }
}

/** Writes the state through a temporary file, so a crash never leaves half a file behind. */
export async function writePause(dataDir: string, paused: boolean, now: Date = new Date()): Promise<PauseState> {
  const state: PauseState = paused ? { paused: true, since: now.toISOString() } : NOT_PAUSED
  await mkdir(dataDir, { recursive: true })
  const file = pauseFileOf(dataDir)
  await writeFile(`${file}.tmp`, JSON.stringify(state) + "\n")
  await rename(`${file}.tmp`, file)
  return state
}

/**
 * Why a request is refused while paused, or undefined when it may go on. Stop, status, result, wait and answer still
 * work: they finish or look at running jobs. Pausing does not stop a job that is already running.
 */
export function refusalWhilePaused(action: string, state: PauseState): string | undefined {
  if (!state.paused || !NEW_WORK.has(action)) return undefined
  const since = state.since === undefined ? "" : ` since ${state.since}`
  return `Background agents are paused${since}: no new work starts (start, send, resume). Jobs already running keep going; see them with \`yukioshi jobs list\`. To start again, run \`yukioshi jobs unpause\` in your own terminal.`
}

/** The backend calls that start or send new work, with the request action each one answers to (see run.ts). */
const NEW_WORK_CALLS: Readonly<Record<string, string>> = {
  "job.start": "start",
  "job.send": "send",
  "job.resume": "resume",
}

/** The refusal of a call made while paused. A caller that shows a notice catches this type. */
export class PausedError extends Error {
  constructor(message: string) {
    super(message)
    this.name = "PausedError"
  }
}

/**
 * The client with the pause in front of its calls that start or send work. A client path that calls the backend
 * directly (the TUI does) goes through this wrapper, so a new call site cannot skip the pause. The state is read at
 * each call: a pause that starts while the TUI runs holds at once.
 */
export function pausedClient(client: AgentsClient, read: () => Promise<PauseState>): AgentsClient {
  return {
    call: async (method, params, options) => {
      const action = NEW_WORK_CALLS[method]
      if (action !== undefined) {
        const refusal = refusalWhilePaused(action, await read())
        if (refusal !== undefined) throw new PausedError(refusal)
      }
      return client.call(method, params, options)
    },
    events: (options) => client.events(options),
    watchUsage: (options) => client.watchUsage(options),
    close: () => client.close(),
  }
}
