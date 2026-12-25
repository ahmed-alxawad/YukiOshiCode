import { spawn, type ChildProcess } from "node:child_process"
import { closeSync, openSync } from "node:fs"
import { AgentsError } from "./errors"
import { Connection, type ConnectionHandlers } from "./connection"
import { backendEnvironment } from "./env"
import { logPath } from "./socket"
import { sleep, throwIfAborted } from "./util"

const START_TIMEOUT_MS = 10_000
const POLL_MS = 100
const PROBE_TIMEOUT_MS = 1000
// A backend that exits right away may still have lost a race to a sibling that is listening.
const EXIT_GRACE_MS = 1000

/**
 * Starts the program detached, so it outlives this process. Its output goes to the log file. The
 * backend itself works out the socket from the data folder.
 */
export function startBackend(program: string, dataDir: string): ChildProcess {
  const log = openSync(logPath(dataDir), "a")
  try {
    const child = spawn(program, ["--data-dir", dataDir], {
      detached: true,
      stdio: ["ignore", log, log],
      env: backendEnvironment(),
      windowsHide: true,
    })
    child.unref()
    return child
  } finally {
    closeSync(log)
  }
}

/** Polls the socket until the new backend answers. Gives up after 10 seconds. */
export async function waitUntilReachable(
  socket: string,
  child: ChildProcess,
  dataDir: string,
  handlers: ConnectionHandlers,
  signal?: AbortSignal,
): Promise<Connection> {
  const exit: { spawnError?: Error; exitedAt?: number; description?: string } = {}
  child.once("error", (error) => {
    exit.spawnError = error
  })
  child.once("exit", (code, signalName) => {
    exit.exitedAt = Date.now()
    exit.description = signalName ? `signal ${signalName}` : `code ${code}`
  })

  const deadline = Date.now() + START_TIMEOUT_MS
  const fail = (reason: string) =>
    new AgentsError(
      "start_failed",
      `The agent backend could not be started: ${reason} Its log is at ${logPath(dataDir)}.`,
    )
  for (;;) {
    throwIfAborted(signal, "Starting the agent backend")
    try {
      return await Connection.open(socket, PROBE_TIMEOUT_MS, handlers)
    } catch (error) {
      if (!(error instanceof AgentsError && error.code === "not_running")) throw error
    }
    if (exit.spawnError) throw fail(`The program could not run: ${exit.spawnError.message}.`)
    if (exit.exitedAt !== undefined && Date.now() - exit.exitedAt > EXIT_GRACE_MS) {
      throw fail(`It exited with ${exit.description}.`)
    }
    if (Date.now() >= deadline) throw fail("It did not open its socket in time.")
    await sleep(POLL_MS, signal)
  }
}
