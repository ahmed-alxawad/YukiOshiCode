import type { AgentsClient, ConnectOptions, Methods } from "./api"
import type { Connection } from "./connection"
import { AgentsError } from "./errors"
import { streamEvents } from "./events"
import { NO_SANDBOX_WARNING, openSession } from "./session"
import type { Event, JobInfo, Network, Policy, UsageUpdate } from "./types"
import { watchUsageStream } from "./usage-watch"
import { sleep } from "./util"

/** How long close() lets the calls already made answer before it closes the connection. */
const CLOSE_GRACE_MS = 2000

/** Calls that start agent work in the background. Without a working sandbox they are refused; listing and stopping are not. */
const JOB_STARTS = new Set(["job.start", "job.resume", "job.send", "job.answer"])
/** A later turn of a job. It keeps the job's network level unless the user asked for a wider one. */
const LATER_TURNS = new Set(["job.send", "job.resume"])
const NETWORK_RANK: Record<Network, number> = { off: 0, service: 1, full: 2 }

export function widerNetwork(a: Network, b: Network): boolean {
  return NETWORK_RANK[a] > NETWORK_RANK[b]
}

const DEFAULT_TIMEOUT_MS = 30_000
// Starting an agent process and asking a vendor for usage can take a while.
const SLOW_CALL_TIMEOUT_MS = 60_000
const SLOW_METHODS = new Set(["job.start", "job.resume", "usage.get"])
const DEFAULT_WAIT_SECONDS = 300
// Time added to the requested wait, so that the backend's own answer arrives first.
const WAIT_GRACE_MS = 30_000

/**
 * The options a later connection (a reconnect, or the event stream's) uses. `restartOlder` is the user's answer to one
 * dialog at the first connect: it is never carried over, so a reconnect that meets a busy older backend asks again
 * (and fails with `older_busy`) instead of ending the backend without the user.
 */
export function reconnectOptions(options: ConnectOptions): ConnectOptions {
  const { restartOlder: _answered, ...rest } = options
  return rest
}

export function timeoutFor(method: string, params: unknown): number {
  if (method === "job.wait") {
    const seconds = (params as { seconds?: number }).seconds ?? DEFAULT_WAIT_SECONDS
    return seconds * 1000 + WAIT_GRACE_MS
  }
  return SLOW_METHODS.has(method) ? SLOW_CALL_TIMEOUT_MS : DEFAULT_TIMEOUT_MS
}

type LaterTurn = { job: string; policy: Policy; widen_network?: boolean }

/**
 * Callers build the policy of a message or a resume from the current settings, which may allow more network than the
 * job was started with. The job's level stays the limit; `widen_network` is the user's own yes, which the backend knows as `widen`.
 */
async function keepNetwork(connection: Connection, params: LaterTurn): Promise<object> {
  const { widen_network, ...rest } = params
  if (widen_network) return { ...rest, widen: true }
  const job = (await connection.call("job.get", { job: rest.job }, { timeoutMs: DEFAULT_TIMEOUT_MS })) as JobInfo
  // A backend that does not report the level cannot be asked: the policy goes as it is.
  if (job.network === undefined) return rest
  const asked = rest.policy.network
  const network = asked === undefined || widerNetwork(asked, job.network) ? job.network : asked
  return { ...rest, policy: { ...rest.policy, network } }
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
  private readonly calls = new Set<Promise<unknown>>()

  constructor(options: ConnectOptions, connection: Connection) {
    this.options = reconnectOptions(options)
    this.connection = connection
  }

  async call<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
    options?: { signal?: AbortSignal },
  ): Promise<Methods[M]["result"]> {
    const run = this.run(method, params, options)
    this.calls.add(run)
    const forget = () => this.calls.delete(run)
    run.then(forget, forget)
    return run
  }

  private async run<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
    options?: { signal?: AbortSignal },
  ): Promise<Methods[M]["result"]> {
    const connection = await this.current()
    if (JOB_STARTS.has(method)) {
      refuseJobs(connection)
      await this.checkPresentSettings()
    }
    const sent = LATER_TURNS.has(method) ? await keepNetwork(connection, params as LaterTurn) : params
    const result = await connection.call(method, sent, {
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

  watchUsage(options: { signal?: AbortSignal } = {}): AsyncIterable<UsageUpdate> {
    const signals = [options.signal, this.closing.signal].filter(
      (signal): signal is AbortSignal => signal !== undefined,
    )
    return watchUsageStream(this.options, { signal: AbortSignal.any(signals) })
  }

  /**
   * Ends the client. Calls already made get a short time to answer first, so that a caller who did not wait for them
   * does not meet a `connection_lost` it never asked for; calls made after this are refused.
   */
  async close(): Promise<void> {
    const pending = [...this.calls].map((call) => call.catch(() => undefined))
    if (pending.length > 0) await Promise.race([Promise.all(pending), sleep(CLOSE_GRACE_MS)])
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

  /**
   * The settings can change while this client stays connected. Before a job starts they are read again and given to
   * the backend as on a new connection: it takes them, or the start is refused. Unreadable settings refuse it too.
   */
  private async checkPresentSettings(): Promise<void> {
    if (!this.options.currentSettings) return
    const fresh = await this.options.currentSettings()
    const probe = await openSession(reconnectOptions({ ...this.options, ...fresh }))
    try {
      refuseJobs(probe)
    } finally {
      probe.close()
    }
  }

  private async reopen(): Promise<Connection> {
    // A failed read makes no connection: a backend must not be started or used with settings that may be looser.
    const fresh = this.options.currentSettings ? await this.options.currentSettings() : {}
    const connection = await openSession(reconnectOptions({ ...this.options, ...fresh }))
    if (this.closing.signal.aborted) {
      connection.close()
      throw new AgentsError("closed", "This agents client was closed while it reconnected.")
    }
    this.connection = connection
    return connection
  }
}

function refuseJobs(connection: Connection): void {
  if (!connection.jobsAllowed) throw new AgentsError("no_sandbox", connection.refusal ?? NO_SANDBOX_WARNING)
}
