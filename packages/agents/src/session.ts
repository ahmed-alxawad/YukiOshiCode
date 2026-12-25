import type { ConnectOptions } from "./api"
import { Connection, type ConnectionHandlers } from "./connection"
import { AgentsError } from "./errors"
import { PROTOCOL_VERSION, UNSUPPORTED_PROTOCOL, type HelloResult } from "./protocol"
import { resolveProgram } from "./program"
import { ensureAgentsDir, socketPath } from "./socket"
import { startBackend, waitUntilReachable } from "./start"
import { sleep, throwIfAborted } from "./util"

const HELLO_TIMEOUT_MS = 5000
const FINISH_TIMEOUT_MS = 10_000
// Running turns of the old backend end before it exits. Long turns make the wait long too.
const DRAIN_TIMEOUT_MS = 120_000
const DRAIN_POLL_MS = 200
const PROBE_TIMEOUT_MS = 1000

/**
 * Returns a connection to a backend that speaks this protocol: an open one, or a freshly started
 * one. An older backend is asked to finish first; a newer one is an error, because this client
 * cannot know what it expects.
 */
export async function openSession(options: ConnectOptions, handlers: ConnectionHandlers = {}): Promise<Connection> {
  const running = await openIfRunning(socketPath(options.dataDir), handlers, options.signal)
  if (!running) return startSession(options, handlers)

  const protocol = await negotiate(running)
  if (protocol === PROTOCOL_VERSION) return running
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
 * Says hello with this client's version. A backend with another version refuses and names its own
 * (error -32010, with `data.expected`). Then hello is said again with that version, so the
 * connection is greeted and can be used, for example to ask an older backend to finish.
 * Returns the version the greeted backend speaks.
 */
async function negotiate(connection: Connection): Promise<number> {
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

async function hello(connection: Connection, asked: number): Promise<number> {
  const result = await connection.call(
    "hello",
    { protocol_version: asked },
    { timeoutMs: HELLO_TIMEOUT_MS },
  )
  if (!isHelloResult(result)) {
    connection.close()
    throw new AgentsError(
      "protocol",
      "The agent backend answered hello with an unexpected message. Update YukiOshi Code.",
    )
  }
  return result.protocol_version
}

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
      "The running agent backend is older than this YukiOshi Code, and starting its replacement is not allowed here.",
    )
  }
  await running.call("server.finish", {}, { timeoutMs: FINISH_TIMEOUT_MS })
  running.close()
  await waitUntilGone(socketPath(options.dataDir), options.signal)
  return startSession(options, handlers)
}

/** Waits until the old backend has finished its running turns and closed the socket. */
async function waitUntilGone(socket: string, signal?: AbortSignal): Promise<void> {
  const deadline = Date.now() + DRAIN_TIMEOUT_MS
  for (;;) {
    const connection = await openIfRunning(socket, {}, signal)
    if (!connection) return
    connection.close()
    if (Date.now() >= deadline) {
      throw new AgentsError(
        "start_failed",
        "The older agent backend is still finishing its running turns. Try again when they are done.",
      )
    }
    await sleep(DRAIN_POLL_MS, signal)
  }
}

async function startSession(options: ConnectOptions, handlers: ConnectionHandlers): Promise<Connection> {
  if (options.startIfMissing === false) {
    throw new AgentsError("not_running", "No agent backend is running, and this call is not allowed to start one.")
  }
  await ensureAgentsDir(options.dataDir)
  const socket = socketPath(options.dataDir)
  const program = await resolveProgram(options)
  const child = startBackend(program, options.dataDir)
  const connection = await waitUntilReachable(socket, child, options.dataDir, handlers, options.signal)
  const protocol = await negotiate(connection)
  if (protocol !== PROTOCOL_VERSION) {
    connection.close()
    throw new AgentsError(
      "version",
      `The agent backend that was just started speaks protocol ${protocol}, but this YukiOshi Code speaks ` +
        `${PROTOCOL_VERSION}. Reinstall YukiOshi Code.`,
    )
  }
  return connection
}
