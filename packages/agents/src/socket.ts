import { mkdir } from "node:fs/promises"
import { join } from "node:path"
import { AgentsError } from "./errors"

// Unix socket paths are limited to about 108 bytes; stay well below that.
const SOCKET_PATH_LIMIT = 100

export function agentsDir(dataDir: string): string {
  return join(dataDir, "agents")
}

/** Creates the folder with owner-only access. An existing folder keeps its mode. */
export async function ensureAgentsDir(dataDir: string): Promise<string> {
  const dir = agentsDir(dataDir)
  await mkdir(dir, { recursive: true, mode: 0o700 })
  return dir
}

export function logPath(dataDir: string): string {
  return join(agentsDir(dataDir), "agentd.log")
}

/**
 * The backend's own rule: a Unix socket in `agents`, and on Windows the named pipe of the same
 * file name, which is shared by the user's name only (see crates/agentd/src/run.rs).
 */
export function socketPath(dataDir: string): string {
  if (process.platform === "win32") {
    const user = (process.env.USERNAME ?? "").replace(/[^A-Za-z0-9]/g, "")
    return `\\\\.\\pipe\\yukioshi-agentd-${user}.sock`
  }
  const path = join(agentsDir(dataDir), "agentd.sock")
  if (Buffer.byteLength(path) > SOCKET_PATH_LIMIT) {
    throw new AgentsError(
      "socket_path",
      `The agent socket path is too long (${path}). Move the YukiOshi data folder to a shorter path.`,
    )
  }
  return path
}
