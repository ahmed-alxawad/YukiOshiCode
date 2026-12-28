import { createConnection, type Socket } from "node:net"
import { AgentsError } from "./errors"
import { checkSocketSafe } from "./socket"
import { encodeRequest, MAX_LINE_BYTES, type RpcNotification, type RpcResponse } from "./protocol"

export interface CallOptions {
  timeoutMs: number
  signal?: AbortSignal
  /** Told the id of the call as soon as it is sent. A stream's notifications carry that id. */
  onId?: (id: number) => void
}

export interface ConnectionHandlers {
  onNotification?: (method: string, params: unknown) => void
  /** Called once when the connection ends. `error` is null when this side closed it. */
  onClose?: (error: AgentsError | null) => void
}

interface PendingCall {
  resolve: (result: unknown) => void
  reject: (error: AgentsError) => void
  timer: ReturnType<typeof setTimeout>
  onAbort?: () => void
  signal?: AbortSignal
}

const NOT_RUNNING_CODES = new Set(["ENOENT", "ECONNREFUSED"])

/**
 * One socket to the backend. Calls run at the same time and are matched to their answers by id.
 * A call that gets no answer in time is dropped, and an answer that comes later is ignored.
 */
export class Connection {
  private readonly socket: Socket
  private readonly handlers: ConnectionHandlers
  private readonly pending = new Map<number, PendingCall>()
  private nextId = 1
  private buffer = ""
  private closed = false

  private constructor(socket: Socket, handlers: ConnectionHandlers) {
    this.socket = socket
    this.handlers = handlers
    socket.setEncoding("utf8")
    socket.on("data", (chunk: string) => this.onData(chunk))
    socket.on("error", (error: Error) => this.shutdown(lostConnection(error)))
    socket.on("close", () => this.shutdown(null))
  }

  /**
   * Whether background jobs may start on this connection. False when hello does not say that the backend hides the
   * folders from jobs (`hide_folders`) and the user did not turn the agent sandbox off. Set by session.ts after hello;
   * the client refuses the job starts (client.ts).
   */
  jobsAllowed = true
  /** Why job starts are refused, when it is not the hidden folders (see session.ts). */
  refusal?: string

  /**
   * Rejects with `not_running` when nothing listens at the path, `unreachable` otherwise, and with `unsafe_socket` before
   * anything is sent when the socket or its folder is not the user's own (Unix only).
   */
  static async open(path: string, timeoutMs: number, handlers: ConnectionHandlers = {}): Promise<Connection> {
    await checkSocketSafe(path)
    return new Promise((resolve, reject) => {
      const socket = createConnection(path)
      const onError = (error: NodeJS.ErrnoException) => {
        clearTimeout(timer)
        socket.destroy()
        reject(openError(path, error))
      }
      const timer = setTimeout(() => {
        socket.off("error", onError)
        socket.destroy()
        reject(new AgentsError("unreachable", `The agent backend at ${path} did not answer within ${timeoutMs} ms.`))
      }, timeoutMs)
      socket.once("error", onError)
      socket.once("connect", () => {
        clearTimeout(timer)
        socket.off("error", onError)
        resolve(new Connection(socket, handlers))
      })
    })
  }

  get isOpen(): boolean {
    return !this.closed
  }

  call(method: string, params: unknown, options: CallOptions): Promise<unknown> {
    if (this.closed) {
      return Promise.reject(closedError())
    }
    if (options.signal?.aborted) {
      return Promise.reject(abortedError())
    }
    const id = this.nextId++
    const line = encodeRequest(id, method, params)
    if (Buffer.byteLength(line) > MAX_LINE_BYTES) {
      return Promise.reject(
        new AgentsError(
          "protocol",
          `The request ${method} is larger than 8 MiB. Send less text, or pass a file by path.`,
        ),
      )
    }
    options.onId?.(id)
    return new Promise((resolve, reject) => {
      const pending: PendingCall = {
        resolve,
        reject,
        signal: options.signal,
        timer: setTimeout(() => this.expire(id, method, options.timeoutMs), options.timeoutMs),
      }
      if (options.signal) {
        pending.onAbort = () => {
          this.drop(id)
          reject(abortedError())
        }
        options.signal.addEventListener("abort", pending.onAbort, { once: true })
      }
      this.pending.set(id, pending)
      this.socket.write(line)
    })
  }

  close(): void {
    this.shutdown(null)
  }

  private onData(chunk: string): void {
    this.buffer += chunk
    const lines: string[] = []
    let start = 0
    let end = this.buffer.indexOf("\n", start)
    while (end !== -1) {
      lines.push(this.buffer.slice(start, end))
      start = end + 1
      end = this.buffer.indexOf("\n", start)
    }
    this.buffer = this.buffer.slice(start)
    for (const line of lines) {
      if (this.closed) return
      if (line.trim() !== "") this.onLine(line)
    }
    if (!this.closed && this.buffer.length > MAX_LINE_BYTES) {
      this.shutdown(new AgentsError("protocol", "The agent backend sent a line larger than 8 MiB."))
    }
  }

  private onLine(line: string): void {
    let message: Partial<RpcResponse & RpcNotification>
    try {
      message = JSON.parse(line)
    } catch (cause) {
      this.shutdown(
        new AgentsError("protocol", `The agent backend sent a line that is not JSON: ${line.slice(0, 80)}`, {
          cause,
        }),
      )
      return
    }
    if (typeof message !== "object" || message === null) {
      this.shutdown(new AgentsError("protocol", "The agent backend sent a line that is not a JSON-RPC object."))
      return
    }
    if (typeof message.method === "string") {
      this.handlers.onNotification?.(message.method, message.params)
      return
    }
    const response = message as RpcResponse
    if (typeof response.id !== "number") {
      this.shutdown(new AgentsError("protocol", "The agent backend sent an answer without an id."))
      return
    }
    const pending = this.pending.get(response.id)
    if (!pending) return
    this.drop(response.id)
    if (response.error) {
      pending.reject(
        new AgentsError("rpc", response.error.message, {
          rpcCode: response.error.code,
          rpcData: response.error.data,
        }),
      )
      return
    }
    pending.resolve(response.result)
  }

  private expire(id: number, method: string, timeoutMs: number): void {
    const pending = this.pending.get(id)
    if (!pending) return
    this.drop(id)
    pending.reject(
      new AgentsError("timeout", `The agent backend did not answer ${method} within ${timeoutMs} ms.`),
    )
  }

  /** Forgets a call without answering it: its timer and its abort listener go away. */
  private drop(id: number): void {
    const pending = this.pending.get(id)
    if (!pending) return
    this.pending.delete(id)
    clearTimeout(pending.timer)
    if (pending.onAbort) pending.signal?.removeEventListener("abort", pending.onAbort)
  }

  private shutdown(error: AgentsError | null): void {
    if (this.closed) return
    this.closed = true
    this.socket.destroy()
    for (const id of [...this.pending.keys()]) {
      const pending = this.pending.get(id)
      this.drop(id)
      pending?.reject(error ?? closedError())
    }
    this.handlers.onClose?.(error)
  }
}

function openError(path: string, error: NodeJS.ErrnoException): AgentsError {
  if (error.code && NOT_RUNNING_CODES.has(error.code)) {
    return new AgentsError("not_running", `No agent backend answers at ${path}.`, { cause: error })
  }
  return new AgentsError("unreachable", `Cannot reach the agent backend at ${path}: ${error.message}`, {
    cause: error,
  })
}

function lostConnection(error: Error): AgentsError {
  return new AgentsError("connection_lost", `The connection to the agent backend failed: ${error.message}`, {
    cause: error,
  })
}

function closedError(): AgentsError {
  return new AgentsError("connection_lost", "The connection to the agent backend is closed. Call again to reconnect.")
}

function abortedError(): AgentsError {
  return new AgentsError("aborted", "The call was cancelled before the agent backend answered.")
}
