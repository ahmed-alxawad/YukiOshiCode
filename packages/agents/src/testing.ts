// A stand-in for the Rust backend that answers the same wire format (crates/transport). For tests
// only: production code must not import it.
import { createServer, type Server, type Socket } from "node:net"
import { PROTOCOL_VERSION, UNSUPPORTED_PROTOCOL, type RpcRequest } from "./protocol"
import type { Event } from "./types"

// JSON-RPC codes that the Rust transport uses.
const INVALID_PARAMS = -32602
const METHOD_NOT_FOUND = -32601
const NOT_ALLOWED = -32002
const HANDLER_FAILED = -32000

export type FakeHandler = (params: unknown) => unknown

export interface FakeBackendOptions {
  /** Socket path (a Unix socket file, or a named pipe on Windows). */
  socket: string
  protocol?: number
  /** Answers for further methods. A handler that throws sends a JSON-RPC error. */
  handlers?: Record<string, FakeHandler>
  /**
   * The safety settings that hello reports, read at each hello (so a handler of settings.apply can change them). Absent:
   * the backend is an older one that does not report them.
   */
  safety?: Record<string, unknown>
  /** False for an older backend: its hello does not say that it hides folders. */
  hidesFolders?: boolean
  /** server.finish cuts the connection without an answer, as for a client that asks while the backend closes. */
  finishDrops?: boolean
}

export interface FakeBackend {
  /** Every request received, in order. */
  readonly calls: { method: string; params: unknown }[]
  /** Set after `server.finish`. */
  readonly finished: boolean
  /** Resolves when the backend stops listening. */
  readonly done: Promise<void>
  /** Stores the event and sends it to every subscriber. */
  emit(event: Event): void
  /** Ends every open connection, as if the backend crashed. The socket stays up. */
  dropConnections(): void
  /** Sends a notification to every connection that is watching usage (`usage.watch` with `on: true`). */
  notifyWatchers(method: string, params: unknown): void
  /** How many connections are watching usage now. */
  readonly watching: number
  close(): Promise<void>
}

interface Subscriber {
  socket: Socket
  id: number
  jobs: string[] | undefined
}

export function startFakeBackend(options: FakeBackendOptions): Promise<FakeBackend> {
  const protocol = options.protocol ?? PROTOCOL_VERSION
  const handlers = options.handlers ?? {}
  const calls: { method: string; params: unknown }[] = []
  const history: Event[] = []
  const subscribers = new Set<Subscriber>()
  const usageWatchers = new Set<Socket>()
  const clients = new Set<Socket>()
  const greeted = new WeakSet<Socket>()
  let finished = false
  let resolveDone: () => void = () => {}
  const done = new Promise<void>((resolve) => {
    resolveDone = resolve
  })

  const send = (socket: Socket, message: unknown) => {
    socket.write(`${JSON.stringify(message)}\n`)
  }
  const respond = (socket: Socket, id: number, outcome: { result?: unknown; error?: unknown }) => {
    send(socket, { jsonrpc: "2.0", id, ...outcome })
  }
  const fail = (socket: Socket, id: number, code: number, message: string, data?: unknown) => {
    respond(socket, id, { error: data === undefined ? { code, message } : { code, message, data } })
  }

  const answer = (socket: Socket, request: RpcRequest) => {
    if (request.method === "hello") {
      greet(socket, request)
      return
    }
    if (!greeted.has(socket)) {
      fail(socket, request.id, NOT_ALLOWED, "send hello first, with the protocol version")
      return
    }
    if (request.method === "server.finish") {
      finished = true
      if (options.finishDrops) socket.destroy()
      else respond(socket, request.id, { result: null })
      setTimeout(() => void server.close(), 0)
      return
    }
    if (request.method === "events.subscribe") {
      subscribeTo(socket, request)
      return
    }
    const handler = handlers[request.method]
    if (!handler) {
      fail(socket, request.id, METHOD_NOT_FOUND, `method not found: ${request.method}`)
      return
    }
    if (request.method === "usage.watch") watchUsage(socket, (request.params as { on?: unknown } | null)?.on === true)
    try {
      respond(socket, request.id, { result: handler(request.params) })
    } catch (error) {
      // A handler may choose the JSON-RPC code of its error, as the backend does for refused calls.
      const code = (error as { rpcCode?: number }).rpcCode ?? HANDLER_FAILED
      fail(socket, request.id, code, (error as Error).message, (error as { rpcData?: unknown }).rpcData)
    }
  }

  const greet = (socket: Socket, request: RpcRequest) => {
    const asked = (request.params as { protocol_version?: unknown } | null)?.protocol_version
    if (typeof asked !== "number") {
      fail(socket, request.id, INVALID_PARAMS, 'hello needs "protocol_version": a number')
      return
    }
    if (asked !== protocol) {
      fail(socket, request.id, UNSUPPORTED_PROTOCOL, `protocol version ${asked} is not supported`, {
        expected: protocol,
        got: asked,
      })
      return
    }
    greeted.add(socket)
    respond(socket, request.id, { result: {
        protocol_version: protocol,
        ...(options.hidesFolders === false ? {} : { hide_folders: true }),
        ...options.safety,
      } })
  }

  // The first value answers the call; the rest arrive as `event` notifications tagged with the id.
  const subscribeTo = (socket: Socket, request: RpcRequest) => {
    const { after = 0, jobs } = (request.params ?? {}) as { after?: number; jobs?: string[] }
    const subscriber: Subscriber = { socket, id: request.id, jobs }
    subscribers.add(subscriber)
    socket.once("close", () => subscribers.delete(subscriber))
    respond(socket, request.id, { result: { seq: history.length } })
    for (const event of history) {
      if (event.seq > after && (!jobs || jobs.includes(event.job))) sendEvent(subscriber, event)
    }
  }

  // A connection counts as a usage window while it watches; a closed one counts as off.
  const watchUsage = (socket: Socket, on: boolean) => {
    if (!on) {
      usageWatchers.delete(socket)
      return
    }
    usageWatchers.add(socket)
    socket.once("close", () => usageWatchers.delete(socket))
  }

  const sendEvent = (subscriber: Subscriber, event: Event) => {
    send(subscriber.socket, { jsonrpc: "2.0", method: "event", params: { id: subscriber.id, value: event } })
  }

  const server: Server = createServer((socket) => {
    clients.add(socket)
    socket.setEncoding("utf8")
    let buffer = ""
    socket.on("data", (chunk: string) => {
      buffer += chunk
      let end = buffer.indexOf("\n")
      while (end !== -1) {
        const line = buffer.slice(0, end)
        buffer = buffer.slice(end + 1)
        end = buffer.indexOf("\n")
        if (line.trim() === "") continue
        const request = JSON.parse(line) as RpcRequest
        calls.push({ method: request.method, params: request.params })
        answer(socket, request)
      }
    })
    socket.on("error", () => clients.delete(socket))
    socket.on("close", () => clients.delete(socket))
  })
  server.on("close", () => resolveDone())

  return new Promise((resolve, reject) => {
    server.once("error", reject)
    server.listen(options.socket, () => {
      server.off("error", reject)
      resolve({
        calls,
        get finished() {
          return finished
        },
        done,
        emit(event) {
          history.push(event)
          for (const subscriber of subscribers) {
            if (!subscriber.jobs || subscriber.jobs.includes(event.job)) sendEvent(subscriber, event)
          }
        },
        dropConnections() {
          for (const socket of clients) socket.destroy()
        },
        get watching() {
          return usageWatchers.size
        },
        notifyWatchers(method, params) {
          for (const socket of usageWatchers) send(socket, { jsonrpc: "2.0", method, params })
        },
        close() {
          for (const socket of clients) socket.destroy()
          return new Promise((resolve) => {
            if (!server.listening) return resolve()
            server.close(() => resolve())
          })
        },
      })
    })
  })
}
