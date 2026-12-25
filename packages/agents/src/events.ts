import type { ConnectOptions } from "./api"
import type { Connection } from "./connection"
import { isConnectionLost } from "./errors"
import { Mailbox } from "./mailbox"
import { openSession } from "./session"
import type { Event } from "./types"
import { sleep } from "./util"

const SUBSCRIBE_TIMEOUT_MS = 30_000
const RECONNECT_MIN_MS = 200
const RECONNECT_MAX_MS = 5000

export interface EventRequest {
  after?: number
  jobs?: string[]
  signal?: AbortSignal
}

interface StreamNotification {
  id?: number
  value?: Event
  end?: boolean
}

/**
 * Yields the events after `after`, in order, until the signal ends the stream. Each stream has its
 * own connection, so its notifications never mix with the answers to calls. When the connection is
 * lost, or the backend ends the stream, it subscribes again from the last sequence number yielded,
 * so nothing is skipped and nothing is repeated.
 */
export async function* streamEvents(options: ConnectOptions, request: EventRequest): AsyncGenerator<Event> {
  let after = request.after ?? 0
  let delay = RECONNECT_MIN_MS
  while (!request.signal?.aborted) {
    const mailbox = new Mailbox<Event>()
    let streamId: number | undefined
    const connection = await openSession(options, {
      onNotification: (method, params) => {
        if (method !== "event") return
        const notification = (params ?? {}) as StreamNotification
        if (notification.id !== streamId) return
        if (notification.end) mailbox.close(null)
        else if (notification.value) mailbox.push(notification.value)
      },
      onClose: (error) => mailbox.close(error),
    })
    const stop = () => mailbox.close(null)
    request.signal?.addEventListener("abort", stop, { once: true })
    // The signal may have fired while the connection was opening.
    if (request.signal?.aborted) stop()
    try {
      await subscribe(connection, after, request.jobs, (id) => {
        streamId = id
      })
      delay = RECONNECT_MIN_MS
      for (let event = await mailbox.next(); event !== undefined; event = await mailbox.next()) {
        if (event.seq <= after) continue
        after = event.seq
        if (request.jobs && !request.jobs.includes(event.job)) continue
        yield event
      }
    } catch (error) {
      if (!isConnectionLost(error)) throw error
    } finally {
      request.signal?.removeEventListener("abort", stop)
      connection.close()
    }
    if (request.signal?.aborted) return
    await sleep(delay, request.signal).catch((waitError: unknown) => {
      if (!request.signal?.aborted) throw waitError
    })
    delay = Math.min(delay * 2, RECONNECT_MAX_MS)
  }
}

function subscribe(
  connection: Connection,
  after: number,
  jobs: string[] | undefined,
  onId: (id: number) => void,
): Promise<unknown> {
  return connection.call("events.subscribe", { after, jobs }, { timeoutMs: SUBSCRIBE_TIMEOUT_MS, onId })
}
