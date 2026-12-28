import { lstat, mkdir } from "node:fs/promises"
import { dirname, join } from "node:path"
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

/**
 * Before connecting to the backend's Unix socket: the socket and its folder must belong to this user, the folder must be
 * a real folder that others cannot write to, and neither may be a link. Otherwise nothing is sent. A missing folder or
 * socket is left to the connect, which then says that no backend runs. Windows named pipes are not checked here.
 */
export async function checkSocketSafe(socket: string): Promise<void> {
  if (process.platform === "win32") return
  const uid = process.getuid?.()
  if (uid === undefined) throw unsafeSocket(socket, "this process has no user id to compare with")
  const folder = await statOrNull(dirname(socket), socket)
  if (folder === null) return
  if (folder.isSymbolicLink() || !folder.isDirectory()) throw unsafeSocket(socket, "its folder is not a real folder")
  if (folder.uid !== uid) throw unsafeSocket(socket, "its folder belongs to another user")
  if ((folder.mode & 0o022) !== 0) throw unsafeSocket(socket, "its folder can be written by other users")
  const entry = await statOrNull(socket, socket)
  if (entry === null) return
  if (entry.isSymbolicLink()) throw unsafeSocket(socket, "the socket is a link")
  if (!entry.isSocket()) throw unsafeSocket(socket, "the socket path is not a socket")
  if (entry.uid !== uid) throw unsafeSocket(socket, "the socket belongs to another user")
}

async function statOrNull(path: string, socket: string) {
  try {
    return await lstat(path)
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null
    throw unsafeSocket(socket, `${path} cannot be checked: ${(error as Error).message}`)
  }
}

function unsafeSocket(socket: string, why: string): AgentsError {
  return new AgentsError(
    "unsafe_socket",
    `The agent backend socket at ${socket} is not safe to use (${why}), so YukiOshi Code did not connect to it. ` +
      "Check that the YukiOshi data folder and its agents folder belong to your user, are not links, and are not writable " +
      "by other users; then try again.",
  )
}
