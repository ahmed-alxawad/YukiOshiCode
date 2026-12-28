/**
 * `not_running`: no backend answers at the socket. `connection_lost`: the socket closed, the call
 * may or may not have run. `rpc`: the backend answered with an error (see `rpcCode`).
 */
export type AgentsErrorCode =
  | "aborted"
  | "closed"
  | "connection_lost"
  | "not_running"
  | "no_sandbox"
  | "older_busy"
  | "program"
  | "protocol"
  | "rpc"
  | "socket_path"
  | "start_failed"
  | "timeout"
  | "unreachable"
  | "unsafe_socket"
  | "version"

export class AgentsError extends Error {
  readonly code: AgentsErrorCode
  readonly rpcCode?: number
  readonly rpcData?: unknown

  constructor(
    code: AgentsErrorCode,
    message: string,
    options?: { cause?: unknown; rpcCode?: number; rpcData?: unknown },
  ) {
    super(message, { cause: options?.cause })
    this.name = "AgentsError"
    this.code = code
    this.rpcCode = options?.rpcCode
    this.rpcData = options?.rpcData
  }
}

export function isConnectionLost(error: unknown): boolean {
  return error instanceof AgentsError && error.code === "connection_lost"
}
