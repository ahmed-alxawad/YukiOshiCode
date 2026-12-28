/** Goes up together with the Rust constant PROTOCOL_VERSION in crates/protocol/src/lib.rs. */
export const PROTOCOL_VERSION = 1

/** Lines above this size are refused by the backend, in both directions. */
export const MAX_LINE_BYTES = 8 * 1024 * 1024

/** Answer to `hello`. The backend names the version it speaks, even when it differs. */
export interface HelloResult {
  protocol_version: number
  /** The safety settings and keep_running, from protocol 1 on: an older backend does not send them (see settings.ts). */
  [field: string]: unknown
}

/** Code of the JSON-RPC error for a protocol version the backend does not speak. */
export const UNSUPPORTED_PROTOCOL = -32010

export interface RpcRequest {
  jsonrpc: "2.0"
  id: number
  method: string
  params: unknown
}

export interface RpcResponse {
  jsonrpc: "2.0"
  id: number | null
  result?: unknown
  error?: { code: number; message: string; data?: unknown }
}

export interface RpcNotification {
  jsonrpc: "2.0"
  method: string
  params?: unknown
}

export function encodeRequest(id: number, method: string, params: unknown): string {
  const request: RpcRequest = { jsonrpc: "2.0", id, method, params }
  return `${JSON.stringify(request)}\n`
}
