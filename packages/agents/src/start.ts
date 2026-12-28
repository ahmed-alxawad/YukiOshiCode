import { spawn, type ChildProcess } from "node:child_process"
import { closeSync, openSync } from "node:fs"
import type { ConnectOptions, VmOptions } from "./api"
import { AgentsError } from "./errors"
import { Connection, type ConnectionHandlers } from "./connection"
import { childEnvironment } from "@yukioshi/util/child-env"
import { backendEnvironment } from "./env"
import { logPath } from "./socket"
import { sleep, throwIfAborted } from "./util"

const START_TIMEOUT_MS = 10_000
const POLL_MS = 100
const PROBE_TIMEOUT_MS = 1000
// A backend that exits right away may still have lost a race to a sibling that is listening.
const EXIT_GRACE_MS = 1000

type BackendOptions = Pick<ConnectOptions, "dataDir" | "keepRunning" | "programs" | "maxRunning" | "allowHosts" | "sandbox" | "envKeep" | "vm" | "requireAgentSandbox">

/**
 * The arguments of a backend that is started now. Its options are fixed at its start: a backend
 * that is already running keeps the ones it was started with.
 */
export function backendArguments(options: BackendOptions, platform: NodeJS.Platform = process.platform): string[] {
  const args = ["--data-dir", options.dataDir]
  if (options.keepRunning) args.push("--keep-running")
  if (options.maxRunning !== undefined) args.push("--max-running", String(options.maxRunning))
  for (const [agent, program] of Object.entries(options.programs ?? {})) {
    if (program !== undefined) args.push("--program", `${agent}=${program}`)
  }
  if (options.requireAgentSandbox) args.push("--require-agent-sandbox")
  for (const host of options.allowHosts ?? []) args.push("--allow-host", host)
  if (options.sandbox !== undefined) args.push("--agent-sandbox", options.sandbox ? "on" : "off")
  // The Windows job sandbox is on by default: it is off only when the user turned the agent sandbox off.
  if (platform === "win32" && options.sandbox !== false) args.push("--windows-sandbox", "on")
  for (const [agent, names] of Object.entries(options.envKeep ?? {})) {
    for (const name of names ?? []) args.push("--env-keep", `${agent}=${name}`)
  }
  if (options.vm !== undefined) args.push(...vmArguments(options.vm))
  return args
}

/**
 * The container options of a backend started now. Only the complete pairs are valid: an engine that is not off needs an
 * image, and an image needs an engine that is not off. A half setting is refused here, never started open.
 */
export function vmArguments(vm: VmOptions): string[] {
  const image = vm.image?.trim() ?? ""
  // Off is the backend's default, so no flag is passed: the same command line as before the setting existed.
  if (vm.engine === "off") {
    if (vm.image !== undefined) {
      throw new AgentsError("start_failed", "The container image is set but the container engine is off: set both, or remove the image. The agent backend was not started.")
    }
    return []
  }
  if (image === "") {
    throw new AgentsError("start_failed", `The container engine is ${vm.engine}, but no image is set: set the image you built, or set the engine to off. The agent backend was not started.`)
  }
  return ["--agent-vm", vm.engine, "--vm-image", image]
}

/**
 * Starts the program detached, so it outlives this process. Its output goes to the log file. The
 * backend itself works out the socket from the data folder.
 */
export function startBackend(program: string, options: BackendOptions): ChildProcess {
  const log = openSync(logPath(options.dataDir), "a")
  try {
    const child = spawn(program, backendArguments(options), {
      detached: true,
      stdio: ["ignore", log, log],
      env: backendEnvironment(childEnvironment()),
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
