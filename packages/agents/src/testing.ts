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
      respond(socket, request.id, { result: null })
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
    try {
      respond(socket, request.id, { result: handler(request.params) })
    } catch (error) {
      fail(socket, request.id, HANDLER_FAILED, (error as Error).message)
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
    respond(socket, request.id, { result: { protocol_version: protocol } })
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
