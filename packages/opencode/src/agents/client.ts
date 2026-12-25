import { Global } from "@yukioshi/core/global"
import type { AgentsClient, Connect } from "@yukioshi/agents"
import { embeddedBackend } from "../agent-backend/embedded"

export interface OpenOptions {
  /** Replaces the backend connection, for tests. */
  readonly connect?: Connect
  readonly signal?: AbortSignal
}

/** Connects to the agent backend of this user, starting it when no client has yet. */
export async function openClient(options: OpenOptions = {}): Promise<AgentsClient> {
  const connect = options.connect ?? (await import("@yukioshi/agents")).connect
  return connect({
    dataDir: Global.Path.data,
    embedded: await embeddedBackend(),
    startIfMissing: true,
    signal: options.signal,
  })
}
