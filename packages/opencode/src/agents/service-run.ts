// What the user service runs: `yukioshi agents service run`. It starts the agent backend of this user and stays
// in the foreground until the backend ends, passing signals on and the backend's exit code back.
//
// When a backend already runs for this data folder (one the terminal started, say), the service does not fail and
// does not start a second one. It waits and checks again, and starts its own when that backend has ended. So a
// restart policy never sees an error here, and the service never loops.

import { spawn } from "child_process"
import { AgentsError, connect } from "@yukioshi/agents"
import { backendEnvironment } from "@yukioshi/agents/env"
import { embeddedBackend, extractBackend } from "../agent-backend/embedded"

export const RECHECK_MS = 30_000
const FORWARDED_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"] as const

/** Whether a backend answers for this data folder. A backend that speaks another version counts as running. */
export async function backendRunning(dataDir: string): Promise<boolean> {
  try {
    const client = await connect({ dataDir, startIfMissing: false })
    await client.close()
    return true
  } catch (error) {
    if (error instanceof AgentsError && error.code === "not_running") return false
    if (error instanceof AgentsError && error.code === "version") return true
    throw error
  }
}

/** The copy of the backend that this build embeds, installed in the data folder. */
async function installedBackend(dataDir: string): Promise<string> {
  const embedded = await embeddedBackend()
  if (!embedded) {
    throw new Error("This YukiOshi Code build has no agent backend, so the service cannot start one. Use a release build.")
  }
  return extractBackend(embedded, dataDir)
}

/** Runs the backend in the foreground, passes the stop signals on, and resolves with its exit code. */
export function runBackendForeground(
  program: string,
  dataDir: string,
  start: typeof spawn = spawn,
  signals: NodeJS.EventEmitter = process,
): Promise<number> {
  const child = start(program, ["--data-dir", dataDir, "--keep-running"], {
    stdio: "inherit",
    env: backendEnvironment(),
    windowsHide: true,
  })
  return new Promise<number>((resolve, reject) => {
    const forward = (signal: NodeJS.Signals) => () => child.kill(signal)
    const forwarders = FORWARDED_SIGNALS.map((signal) => [signal, forward(signal)] as const)
    const stop = () => {
      for (const [signal, handler] of forwarders) signals.removeListener(signal, handler)
    }
    for (const [signal, handler] of forwarders) signals.on(signal, handler)
    child.once("error", (error) => {
      stop()
      reject(new Error(`The agent backend could not run (${program}): ${error.message}`))
    })
    child.once("exit", (code) => {
      stop()
      resolve(code ?? 1)
    })
  })
}

export interface ServiceRunDeps {
  readonly isRunning: (dataDir: string) => Promise<boolean>
  readonly install: (dataDir: string) => Promise<string>
  readonly runForeground: (program: string, dataDir: string) => Promise<number>
  readonly sleep: (ms: number) => Promise<void>
  readonly log: (line: string) => void
}

const defaultDeps: ServiceRunDeps = {
  isRunning: backendRunning,
  install: installedBackend,
  runForeground: runBackendForeground,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  log: (line) => console.error(line),
}

/** Waits while another backend holds the folder, then runs this user's backend and returns its exit code. */
export async function runService(dataDir: string, deps: ServiceRunDeps = defaultDeps): Promise<number> {
  let announced = false
  while (await deps.isRunning(dataDir)) {
    if (!announced) {
      deps.log("A backend already runs for this data folder. The service starts its own when that one ends.")
      announced = true
    }
    await deps.sleep(RECHECK_MS)
  }
  const program = await deps.install(dataDir)
  return deps.runForeground(program, dataDir)
}
