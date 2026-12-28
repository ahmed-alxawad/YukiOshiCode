// Minimal JSON-RPC 2.0 connection over a byte stream with LSP Content-Length framing.
import type { Readable, Writable } from "node:stream"

const MAX_FRAME_BYTES = 64 * 1024 * 1024
const METHOD_NOT_FOUND = -32601
const INTERNAL_ERROR = -32603

export class RpcError extends Error {
  constructor(
    readonly method: string,
    readonly code: number,
    message: string,
  ) {
    super(message)
  }
}

export interface Connection {
  readonly closed: Promise<void>
  request(method: string, params: unknown, timeoutMs: number): Promise<unknown>
  notify(method: string, params: unknown): void
  onNotification(handler: (method: string, params: unknown) => void): void
  /** Answers a request sent by the server. Unhandled methods get MethodNotFound. */
  onRequest(handler: (method: string, params: unknown) => unknown): void
  close(): void
}

interface Pending {
  readonly method: string
  readonly resolve: (value: unknown) => void
  readonly reject: (error: Error) => void
  readonly timer: ReturnType<typeof setTimeout>
}

export function connect(reader: Readable, writer: Writable): Connection {
  let nextID = 1
  let closed = false
  let buffer: Buffer = Buffer.alloc(0)
  const pending = new Map<number, Pending>()
  let onNotification: (method: string, params: unknown) => void = () => {}
  let onRequest: (method: string, params: unknown) => unknown = (method) => {
    throw new RpcError(method, METHOD_NOT_FOUND, `method not found: ${method}`)
  }
  let resolveClosed: () => void = () => {}
  const closedPromise = new Promise<void>((resolve) => (resolveClosed = resolve))

  const send = (message: object) => {
    if (closed) return
    const body = Buffer.from(JSON.stringify(message), "utf8")
    writer.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "ascii"), body]))
  }

  const finish = (reason: string) => {
    if (closed) return
    closed = true
    for (const [id, item] of pending) {
      clearTimeout(item.timer)
      item.reject(new RpcError(item.method, INTERNAL_ERROR, `connection closed: ${reason}`))
      pending.delete(id)
    }
    resolveClosed()
  }

  const dispatch = (message: any) => {
    if (message.method !== undefined && message.id !== undefined) {
      Promise.resolve()
        .then(() => onRequest(message.method, message.params))
        .then(
          (result) => send({ jsonrpc: "2.0", id: message.id, result: result ?? null }),
          (error: unknown) =>
            send({
              jsonrpc: "2.0",
              id: message.id,
              error: {
                code: error instanceof RpcError ? error.code : INTERNAL_ERROR,
                message: error instanceof Error ? error.message : String(error),
              },
            }),
        )
      return
    }
    if (message.id !== undefined) {
      const item = pending.get(message.id)
      if (!item) return
      pending.delete(message.id)
      clearTimeout(item.timer)
      if (message.error) {
        item.reject(new RpcError(item.method, message.error.code ?? INTERNAL_ERROR, String(message.error.message)))
      } else {
        item.resolve(message.result)
      }
      return
    }
    if (typeof message.method === "string") onNotification(message.method, message.params)
  }

  reader.on("data", (chunk: Buffer) => {
    buffer = Buffer.concat([buffer, chunk])
    for (;;) {
      const headerEnd = buffer.indexOf("\r\n\r\n")
      if (headerEnd === -1) return
      const match = /Content-Length:\s*(\d+)/i.exec(buffer.subarray(0, headerEnd).toString("ascii"))
      if (!match) return finish("frame without Content-Length")
      const length = Number(match[1])
      if (length > MAX_FRAME_BYTES) return finish("frame too large")
      const start = headerEnd + 4
      if (buffer.length < start + length) return
      const body = buffer.subarray(start, start + length)
      buffer = buffer.subarray(start + length)
      let message: unknown
      try {
        message = JSON.parse(body.toString("utf8"))
      } catch {
        continue
      }
      if (typeof message === "object" && message !== null) dispatch(message)
    }
  })
  reader.on("error", () => finish("read error"))
  reader.on("close", () => finish("stream closed"))
  writer.on("error", () => finish("write error"))

  return {
    closed: closedPromise,
    request(method, params, timeoutMs) {
      if (closed) return Promise.reject(new RpcError(method, INTERNAL_ERROR, "connection closed"))
      const id = nextID++
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          pending.delete(id)
          reject(new RpcError(method, INTERNAL_ERROR, `${method} timed out after ${timeoutMs}ms`))
        }, timeoutMs)
        pending.set(id, { method, resolve, reject, timer })
        send({ jsonrpc: "2.0", id, method, params })
      })
    },
    notify(method, params) {
      send({ jsonrpc: "2.0", method, params })
    },
    onNotification(handler) {
      onNotification = handler
    },
    onRequest(handler) {
      onRequest = handler
    },
    close() {
      finish("closed by client")
    },
  }
}
