import type { AgentsClient, ConnectOptions, Methods } from "./api"
import type { Connection } from "./connection"
import { AgentsError } from "./errors"
import { streamEvents } from "./events"
import { openSession } from "./session"
import type { Event } from "./types"

const DEFAULT_TIMEOUT_MS = 30_000
// Starting an agent process and asking a vendor for usage can take a while.
const SLOW_CALL_TIMEOUT_MS = 60_000
const SLOW_METHODS = new Set(["job.start", "job.resume", "usage.get"])
const DEFAULT_WAIT_SECONDS = 300
// Time added to the requested wait, so that the backend's own answer arrives first.
const WAIT_GRACE_MS = 30_000

export function timeoutFor(method: string, params: unknown): number {
  if (method === "job.wait") {
    const seconds = (params as { seconds?: number }).seconds ?? DEFAULT_WAIT_SECONDS
    return seconds * 1000 + WAIT_GRACE_MS
  }
  return SLOW_METHODS.has(method) ? SLOW_CALL_TIMEOUT_MS : DEFAULT_TIMEOUT_MS
}

/**
 * Calls go over one shared connection. When it is lost, the next call opens a new one, starting
 * the backend again if needed. A call that was running then fails with `connection_lost`: it may
 * have happened, so repeat `job.start` only with the same `client_id`.
 */
export class BackendClient implements AgentsClient {
  private connection: Connection | null
  private opening: Promise<Connection> | null = null
  private readonly closing = new AbortController()
  private readonly options: ConnectOptions

  constructor(options: ConnectOptions, connection: Connection) {
    this.options = options
    this.connection = connection
  }

  async call<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
    options?: { signal?: AbortSignal },
  ): Promise<Methods[M]["result"]> {
    const connection = await this.current()
    const result = await connection.call(method, params, {
      timeoutMs: timeoutFor(method, params),
      signal: options?.signal,
    })
    return result as Methods[M]["result"]
  }

  events(options: { after?: number; jobs?: string[]; signal?: AbortSignal } = {}): AsyncIterable<Event> {
    const signals = [options.signal, this.closing.signal].filter(
      (signal): signal is AbortSignal => signal !== undefined,
    )
    return streamEvents(this.options, { ...options, signal: AbortSignal.any(signals) })
  }

  async close(): Promise<void> {
    this.closing.abort()
    this.connection?.close()
    this.connection = null
  }

  private async current(): Promise<Connection> {
    if (this.closing.signal.aborted) {
      throw new AgentsError("closed", "This agents client is closed. Connect again to use the agent backend.")
    }
    if (this.connection?.isOpen) return this.connection
    this.opening ??= this.reopen().finally(() => {
      this.opening = null
    })
    return this.opening
  }

  private async reopen(): Promise<Connection> {
    const connection = await openSession(this.options)
    if (this.closing.signal.aborted) {
      connection.close()
      throw new AgentsError("closed", "This agents client was closed while it reconnected.")
    }
    this.connection = connection
    return connection
  }
}
