import { serverFolders } from "@yukioshi/util/global"
import type { ConnectOptions } from "./api"
import { Connection, type ConnectionHandlers } from "./connection"
import { callOlder } from "./older"
import { AgentsError } from "./errors"
import { PROTOCOL_VERSION, UNSUPPORTED_PROTOCOL, type HelloResult } from "./protocol"
import { resolveProgram } from "./program"
import { ensureAgentsDir, socketPath } from "./socket"
import { startBackend, waitUntilReachable } from "./start"
import {
  hasSettings,
  noticesOf,
  RPC_INVALID_PARAMS,
  RPC_METHOD_NOT_FOUND,
  RPC_NOT_ALLOWED,
  safetyOf,
  safetyOfHello,
  sameSafety,
  type SettingsNotice,
} from "./settings"
import { sleep, throwIfAborted } from "./util"

const HELLO_TIMEOUT_MS = 5000
const FINISH_TIMEOUT_MS = 10_000
// Running turns of the old backend end before it exits. Long turns make the wait long too.
const DRAIN_TIMEOUT_MS = 120_000
const DRAIN_POLL_MS = 200
const PROBE_TIMEOUT_MS = 1000
/** JSON-RPC: the settings changed since they were read (settings.apply with an old revision). */
const RPC_STALE_REVISION = -32004
const STALE_RETRIES = 3
const CLOSING_START_TRIES = 5
const CLOSING_START_WAIT_MS = 100

/**
 * Returns a connection to a backend that speaks this protocol: an open one, or a freshly started
 * one. An older backend is asked to finish first; a newer one is an error, because this client
 * cannot know what it expects.
 */
export async function openSession(options: ConnectOptions, handlers: ConnectionHandlers = {}): Promise<Connection> {
  const socket = socketPath(options.dataDir)
  const running = await openIfRunning(socket, handlers, options.signal)
  if (!running) return startAfterClosing(options, handlers)

  const answer = await negotiate(running).catch(async (error: unknown) => {
    // A backend that is closing (after server.finish) cuts the greeting: it is not usable, and it is not a failure.
    // Wait until it has gone, then start the current one.
    if (!(error instanceof AgentsError && error.code === "connection_lost")) throw error
    await waitUntilGone(socket, options.signal)
    return null
  })
  if (answer === null) return startAfterClosing(options, handlers)
  const protocol = answer.protocol_version
  if (protocol === PROTOCOL_VERSION) {
    noteHidden(running, answer, options)
    try {
      await syncSettings(running, answer, options)
      noteProtection(running, answer, options)
    } catch (error) {
      running.close()
      throw error
    }
    return running
  }
  if (protocol > PROTOCOL_VERSION) {
    running.close()
    throw new AgentsError(
      "version",
      `The running agent backend speaks protocol ${protocol}, but this YukiOshi Code speaks ${PROTOCOL_VERSION}. ` +
        "Update YukiOshi Code.",
    )
  }
  return replaceOlderBackend(options, running, handlers)
}

async function openIfRunning(
  socket: string,
  handlers: ConnectionHandlers,
  signal?: AbortSignal,
): Promise<Connection | null> {
  throwIfAborted(signal, "Connecting to the agent backend")
  try {
    return await Connection.open(socket, PROBE_TIMEOUT_MS, handlers)
  } catch (error) {
    if (error instanceof AgentsError && error.code === "not_running") return null
    throw error
  }
}

/**
 * Makes a running backend use the settings of these options. The backend keeps the settings it was started with, so each
 * connection compares them with hello's answer and sends settings.apply when they differ. Nothing fails because of it:
 * an older backend has no settings to compare, and a call from inside a job is not allowed to change them (the job's
 * own process is then left as it is). A value the backend refuses is reported, and the backend keeps its settings; when
 * that value is stricter than the running settings, the connection fails instead, so that no job runs under the looser ones.
 */
async function syncSettings(connection: Connection, answer: HelloResult, options: ConnectOptions): Promise<void> {
  if (!hasSettings(options)) return
  let current = safetyOfHello(answer)
  if (current === undefined) return
  // The backend takes new settings only with the number of the ones they replace, so two clients cannot silently
  // overwrite each other. A refusal as stale brings the present ones: compare again with those.
  let revision = answer["revision"]
  const notices: SettingsNotice[] = []
  const own = safetyOf(options)
  for (let attempt = 0; ; attempt++) {
    // The backend is shared, and a project may demand the agent's own sandbox where another says nothing. So a
    // connection never lowers the demand of a running backend: it holds until the backend stops.
    const wanted = { ...own, require_agent_sandbox: own.require_agent_sandbox || current.require_agent_sandbox }
    if (sameSafety(current, wanted)) break
    try {
      await connection.call(
        "settings.apply",
        typeof revision === "number" ? { ...wanted, revision } : wanted,
        { timeoutMs: HELLO_TIMEOUT_MS },
      )
      notices.push(...noticesOf(current, wanted))
    } catch (error) {
      if (!(error instanceof AgentsError)) throw error
      if (error.rpcCode === RPC_STALE_REVISION && attempt < STALE_RETRIES) {
        const data = error.rpcData as { settings?: Record<string, unknown>; revision?: unknown } | undefined
        const present = data?.settings && safetyOfHello(data.settings)
        if (present) {
          current = present
          revision = data.revision
          continue
        }
      }
      // A backend without settings.apply cannot be tightened either.
      const cannot = error.rpcCode === RPC_INVALID_PARAMS || error.rpcCode === RPC_METHOD_NOT_FOUND
      if (cannot && noticesOf(current, wanted).some((notice) => notice.kind === "stricter")) {
        // Fail closed: the backend keeps its looser values, and a job must not start or get a message under them.
        throw new AgentsError(
          "rpc",
          "The agent backend refused a safety setting that is stricter than the one it runs with, so the old, looser " +
            `settings would stay in force: ${error.message}. Fix the named setting in the YukiOshi Code settings, then connect again.`,
          { rpcCode: error.rpcCode, rpcData: error.rpcData },
        )
      }
      if (error.rpcCode === RPC_INVALID_PARAMS) notices.push({ kind: "refused", message: error.message })
      else if (error.rpcCode !== RPC_NOT_ALLOWED && error.rpcCode !== RPC_METHOD_NOT_FOUND) throw error
    }
    break
  }
  // keep_running is a start option: the backend that runs keeps it until it restarts.
  const keepRunning = options.keepRunning ?? false
  if (answer.keep_running !== keepRunning) notices.push({ kind: "keep_running", on: keepRunning })
  if (notices.length > 0) options.onSettings?.(notices)
}

/**
 * Says hello with this client's version. A backend with another version refuses and names its own
 * (error -32010, with `data.expected`). Then hello is said again with that version, so the
 * connection is greeted and can be used, for example to ask an older backend to finish.
 * Returns the version the greeted backend speaks.
 */
async function negotiate(connection: Connection): Promise<HelloResult> {
  try {
    return await hello(connection, PROTOCOL_VERSION)
  } catch (error) {
    const expected = expectedVersion(error)
    if (expected === null) {
      connection.close()
      throw error
    }
    return hello(connection, expected).catch((helloError: unknown) => {
      connection.close()
      throw helloError
    })
  }
}

function expectedVersion(error: unknown): number | null {
  if (!(error instanceof AgentsError) || error.rpcCode !== UNSUPPORTED_PROTOCOL) return null
  const expected = (error.rpcData as { expected?: unknown } | undefined)?.expected
  return typeof expected === "number" ? expected : null
}

async function hello(connection: Connection, asked: number): Promise<HelloResult> {
  const result = await connection.call(
    "hello",
    // Always sent, by every client and on every reconnect: not a setting, and no project can change it.
    { protocol_version: asked, hide_folders: serverFolders() },
    { timeoutMs: HELLO_TIMEOUT_MS },
  )
  if (!isHelloResult(result)) {
    connection.close()
    throw new AgentsError(
      "protocol",
      "The agent backend answered hello with an unexpected message. Update YukiOshi Code.",
    )
  }
  return result
}

const hidesFolders = (answer: HelloResult) => answer["hide_folders"] === true

/**
 * Records what hello says about the hidden folders. Without a working sandbox (false or missing) the connection still
 * serves listing, showing and stopping jobs, but starting jobs is refused (client.ts), and the user is warned here.
 * A user who turned the agent sandbox off on purpose gets no warning: that is their own setting.
 */
function noteHidden(connection: Connection, answer: HelloResult, options: ConnectOptions): void {
  if (hidesFolders(answer) || options.sandbox === false) {
    connection.jobsAllowed = true
    return
  }
  connection.jobsAllowed = false
  options.onSettings?.([{ kind: "refused", message: NO_SANDBOX_WARNING }])
}

/**
 * Protection that a running backend cannot be given by settings.apply: the container it was started with, and a
 * setting it is too old to know. Without it job starts are refused; listing, showing and stopping jobs still work.
 */
function noteProtection(connection: Connection, answer: HelloResult, options: ConnectOptions): void {
  const refusal = protectionGap(answer, options)
  if (refusal === undefined) return
  connection.jobsAllowed = false
  connection.refusal = refusal
  options.onSettings?.([{ kind: "refused", message: refusal }])
}

function protectionGap(answer: HelloResult, options: ConnectOptions): string | undefined {
  const vm = options.vm
  if (vm !== undefined && vm.engine !== "off" && (answer["agent_vm"] !== vm.engine || answer["vm_image"] !== vm.image?.trim())) {
    return (
      `The running agent backend was not started with the ${vm.engine} container your settings ask for (background_agents.vm), ` +
      "so agent jobs do not start. It takes this setting only when it starts: let it stop (or run `yukioshi jobs service remove --yes`), then try again."
    )
  }
  if (options.requireAgentSandbox === true && typeof answer["require_agent_sandbox"] !== "boolean") {
    return (
      "The running agent backend is too old to demand the agent's own sandbox (background_agents.require_agent_sandbox), " +
      "so agent jobs do not start. Stop it, then try again."
    )
  }
  return undefined
}

/** Shown when the backend has no working sandbox, and as the error of a refused job start (see client.ts). */
export const NO_SANDBOX_WARNING =
  "The agent sandbox is not working, so YukiOshi Code cannot hide your sign-in folders from agent jobs. " +
  "Agent jobs will not start. Turn the agent sandbox on in the YukiOshi Code settings, then restart the agent backend " +
  "(stop its jobs first, or restart YukiOshi Code). Listing, showing and stopping jobs still work. " +
  "To run agents without the sandbox, turn the sandbox off in the same settings yourself."

const OLDER_BACKEND = "This agent backend speaks an older protocol than this YukiOshi Code, so it is not used. "

function isHelloResult(value: unknown): value is HelloResult {
  if (typeof value !== "object" || value === null) return false
  return typeof (value as Partial<HelloResult>).protocol_version === "number"
}

async function replaceOlderBackend(
  options: ConnectOptions,
  running: Connection,
  handlers: ConnectionHandlers,
): Promise<Connection> {
  if (options.startIfMissing === false) {
    running.close()
    throw new AgentsError(
      "version",
      OLDER_BACKEND + "It ends when no YukiOshi Code window uses it; then the current one starts.",
    )
  }
  try {
    await callOlder(running, "server.finish", {}, FINISH_TIMEOUT_MS)
  } catch (error) {
    // Another client asked first and the backend is already closing: that is what was wanted.
    if (!(error instanceof AgentsError) || error.code !== "connection_lost") throw error
  } finally {
    running.close()
  }
  await waitUntilGone(socketPath(options.dataDir), options.signal)
  return startSession(options, handlers)
}

/** Waits until the old backend has finished its running turns and closed the socket. */
async function waitUntilGone(socket: string, signal?: AbortSignal): Promise<void> {
  const deadline = Date.now() + DRAIN_TIMEOUT_MS
  for (;;) {
    // A backend that is closing can cut a connection off; that is "not gone yet", not a failure.
    const connection = await openIfRunning(socket, {}, signal).catch((error: unknown) => {
      if (error instanceof AgentsError && error.code === "unreachable") return undefined
      throw error
    })
    if (connection === null) return
    connection?.close()
    if (Date.now() >= deadline) {
      throw new AgentsError(
        "start_failed",
        "The older agent backend is still finishing its running turns. Try again when they are done.",
      )
    }
    await sleep(DRAIN_POLL_MS, signal)
  }
}

/**
 * Starts the backend when none answers. A backend that was closing can have its socket gone a moment before its process
 * has released the job store, so a start that fails for the process (it exits) is tried again for a short while.
 */
async function startAfterClosing(options: ConnectOptions, handlers: ConnectionHandlers): Promise<Connection> {
  for (let attempt = 0; ; attempt++) {
    try {
      return await startSession(options, handlers)
    } catch (error) {
      if (!(error instanceof AgentsError && error.code === "start_failed") || attempt >= CLOSING_START_TRIES) throw error
      await sleep(CLOSING_START_WAIT_MS, options.signal)
    }
  }
}

async function startSession(options: ConnectOptions, handlers: ConnectionHandlers): Promise<Connection> {
  if (options.startIfMissing === false) {
    throw new AgentsError("not_running", "No agent backend is running, and this call is not allowed to start one.")
  }
  await ensureAgentsDir(options.dataDir)
  const socket = socketPath(options.dataDir)
  const program = await resolveProgram(options)
  const child = startBackend(program, options)
  const connection = await waitUntilReachable(socket, child, options.dataDir, handlers, options.signal)
  const answer = await negotiate(connection)
  const protocol = answer.protocol_version
  if (protocol !== PROTOCOL_VERSION) {
    connection.close()
    throw new AgentsError(
      "version",
      `The agent backend that was just started speaks protocol ${protocol}, but this YukiOshi Code speaks ` +
        `${PROTOCOL_VERSION}. Reinstall YukiOshi Code.`,
    )
  }
  noteHidden(connection, answer, options)
  // Another backend may have won the start: it is compared with these settings like any running one.
  try {
    await syncSettings(connection, answer, options)
    noteProtection(connection, answer, options)
  } catch (error) {
    connection.close()
    throw error
  }
  return connection
}
