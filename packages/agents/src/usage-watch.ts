import type { ConnectOptions } from "./api"
import type { Connection } from "./connection"
import { AgentsError, isConnectionLost } from "./errors"
import { Mailbox } from "./mailbox"
import { openSession } from "./session"
import type { JobCost, UsageNotice, UsageReport, UsageSnapshot, UsageUpdate } from "./types"
import { sleep } from "./util"

const WATCH_TIMEOUT_MS = 30_000
const RECONNECT_MIN_MS = 200
const RECONNECT_MAX_MS = 5000
/** JSON-RPC: the method is unknown, so the backend is older than the usage watcher. */
const RPC_METHOD_NOT_FOUND = -32601
/** Codes of a backend that is not running, not reachable or not yet started: the watch tries again later. */
const RETRY_CODES = new Set(["not_running", "unreachable", "timeout", "start_failed", "connection_lost"])
const LEVELS = new Set(["20", "5", "empty", "back"])

export interface UsageWatchRequest {
  signal?: AbortSignal
}

/**
 * Yields the usage the backend watches, until the signal ends it: first the current snapshot, then each change and
 * notice. Each watch has its own connection, so its notifications never mix with the answers to calls. When the
 * connection is lost, it watches again after a backoff and yields a new snapshot first. A backend older than the
 * usage watcher ends the stream quietly, as does an abort.
 */
export async function* watchUsageStream(
  options: ConnectOptions,
  request: UsageWatchRequest = {},
): AsyncGenerator<UsageUpdate> {
  let delay = RECONNECT_MIN_MS
  while (!request.signal?.aborted) {
    const mailbox = new Mailbox<UsageUpdate>()
    let connection: Connection
    try {
      connection = await openSession(options, {
        onNotification: (method, params) => {
          const update = updateOf(method, params)
          if (update !== undefined) mailbox.push(update)
        },
        onClose: (error) => mailbox.close(error),
      })
    } catch (error) {
      if (request.signal?.aborted) return
      if (!retryable(error)) throw error
      await waitBeforeRetry(delay, request.signal)
      delay = Math.min(delay * 2, RECONNECT_MAX_MS)
      continue
    }
    const stop = () => mailbox.close(null)
    request.signal?.addEventListener("abort", stop, { once: true })
    // The signal may have fired while the connection was opening.
    if (request.signal?.aborted) stop()
    try {
      const snapshot = await connection.call(
        "usage.watch",
        { on: true },
        { timeoutMs: WATCH_TIMEOUT_MS, signal: request.signal },
      )
      delay = RECONNECT_MIN_MS
      yield { type: "changed", ...snapshotOf(snapshot) }
      for (let update = await mailbox.next(); update !== undefined; update = await mailbox.next()) {
        yield update
      }
    } catch (error) {
      if (error instanceof AgentsError && error.rpcCode === RPC_METHOD_NOT_FOUND) return
      if (request.signal?.aborted) return
      if (!isConnectionLost(error) && !retryable(error)) throw error
    } finally {
      request.signal?.removeEventListener("abort", stop)
      connection.close()
    }
    if (request.signal?.aborted) return
    await waitBeforeRetry(delay, request.signal)
    delay = Math.min(delay * 2, RECONNECT_MAX_MS)
  }
}

/** A call error or a stream end that a new connection may cure. Anything else is the caller's to see. */
function retryable(error: unknown): boolean {
  return error instanceof AgentsError && (isConnectionLost(error) || RETRY_CODES.has(error.code))
}

async function waitBeforeRetry(delay: number, signal?: AbortSignal): Promise<void> {
  await sleep(delay, signal).catch((waitError: unknown) => {
    if (!signal?.aborted) throw waitError
  })
}

/** The notification as the watcher yields it, or undefined for one it does not know or cannot read. */
export function updateOf(method: string, params: unknown): UsageUpdate | undefined {
  if (typeof params !== "object" || params === null) return undefined
  if (method === "usage.changed") {
    const value = params as Record<string, unknown>
    if (!Array.isArray(value.reports) || !Array.isArray(value.costs)) return undefined
    return { type: "changed", reports: value.reports as UsageReport[], costs: value.costs as JobCost[] }
  }
  if (method === "usage.notice") return noticeOf(params as Record<string, unknown>)
  return undefined
}

function noticeOf(value: Record<string, unknown>): UsageUpdate | undefined {
  const resets = value.resets_at
  if (
    typeof value.agent !== "string" ||
    typeof value.window !== "string" ||
    typeof value.level !== "string" ||
    !LEVELS.has(value.level) ||
    typeof value.percent_left !== "number" ||
    !(resets === null || typeof resets === "number")
  ) {
    return undefined
  }
  return {
    type: "notice",
    agent: value.agent as UsageNotice["agent"],
    window: value.window,
    level: value.level as UsageNotice["level"],
    percent_left: value.percent_left,
    resets_at: resets,
  }
}

function snapshotOf(value: unknown): UsageSnapshot {
  // A backend that answers a snapshot without its lists gives nothing to show: an empty list is not a guess.
  const snapshot = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>
  return {
    reports: Array.isArray(snapshot.reports) ? (snapshot.reports as UsageReport[]) : [],
    costs: Array.isArray(snapshot.costs) ? (snapshot.costs as JobCost[]) : [],
  }
}
