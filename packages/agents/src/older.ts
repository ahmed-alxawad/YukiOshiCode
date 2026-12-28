import { execFile } from "node:child_process"
import { readdir, readFile, realpath } from "node:fs/promises"
import { basename, resolve } from "node:path"
import { promisify } from "node:util"
import type { Connection } from "./connection"
import { AgentsError } from "./errors"
import { RPC_NOT_ALLOWED } from "./settings"
import type { JobInfo, JobState } from "./types"

/** Jobs a restart or an end of the backend would cut off: running, waiting for the user, or waiting for their start. */
const BUSY: ReadonlySet<JobState> = new Set(["queued", "starting", "working", "waiting"])
const CALL_TIMEOUT_MS = 30_000

export async function busyJobs(connection: Connection): Promise<number> {
  const jobs = (await callOlder(connection, "job.list", { all: false })) as JobInfo[]
  return jobs.filter((job) => BUSY.has(job.state)).length
}

/**
 * A call that lists or ends the older backend. The backend refuses it (-32002) when this process was started by an
 * agent of its own jobs; the user gets the reason and what to do, not the raw refusal.
 */
export async function callOlder(connection: Connection, method: string, params: object, timeoutMs = CALL_TIMEOUT_MS): Promise<unknown> {
  try {
    return await connection.call(method, params, { timeoutMs })
  } catch (error) {
    if (error instanceof AgentsError && error.rpcCode === RPC_NOT_ALLOWED) {
      throw new AgentsError(
        "rpc",
        "This process was started by an agent job, so it cannot check or restart the agent backend. " +
          "Run the command from your own terminal instead.",
        { rpcCode: error.rpcCode, rpcData: error.rpcData, cause: error },
      )
    }
    throw error
  }
}

/**
 * Ends the backend of this data folder, on the user's word only. On SIGTERM it saves its jobs, and the next backend
 * goes on with those that ran. Returns false when no such process was ended (always on Windows).
 */
export async function endBackend(dataDir: string): Promise<boolean> {
  if (process.platform === "win32") return false
  const folder = await folderKey(dataDir)
  let ended = false
  for (const item of await processes()) {
    if (item.pid === process.pid || !(await isBackendOf(item.command, folder))) continue
    // The process may have ended since it was listed (ESRCH), or belong to another user (EPERM): it is not ended then.
    try {
      process.kill(item.pid, "SIGTERM")
      ended = true
    } catch {
      continue
    }
  }
  return ended
}

/**
 * Whether a command line is the backend of this data folder. The folder is the text after "--data-dir", up to the end
 * of the line or the next " --" option, so a folder with spaces is matched whole, and /a/data does not match /a/data2.
 */
export async function isBackendOf(command: string, folder: string): Promise<boolean> {
  const flag = " --data-dir "
  for (let at = command.indexOf(flag); at !== -1; at = command.indexOf(flag, at + 1)) {
    if (!/agentd|backend/.test(basename(command.slice(0, at)))) continue
    const rest = command.slice(at + flag.length)
    const ends = [rest.length]
    for (let cut = rest.indexOf(" --"); cut !== -1; cut = rest.indexOf(" --", cut + 1)) ends.push(cut)
    for (const end of ends) {
      const given = rest.slice(0, end)
      if (given !== "" && (await folderKey(given)) === folder) return true
    }
  }
  return false
}

/** The folder as the backend sees it: absolute, with links followed, so a relative or linked spelling still matches. */
async function folderKey(dir: string): Promise<string> {
  const absolute = resolve(dir)
  return realpath(absolute).catch(() => absolute)
}

async function processes(): Promise<{ pid: number; command: string }[]> {
  if (process.platform === "linux") {
    const pids = (await readdir("/proc")).filter((name) => /^\d+$/.test(name))
    return Promise.all(
      pids.map(async (pid) => ({
        pid: Number(pid),
        // The arguments are separated by NUL bytes; they become spaces, so the command line reads like ps gives it.
        command: (await readFile(`/proc/${pid}/cmdline`, "utf8").catch(() => ""))
          .replace(/\0$/, "")
          .replaceAll("\0", " "),
      })),
    )
  }
  // Elsewhere ps gives one line per process. -ww keeps long command lines whole.
  const { stdout } = await promisify(execFile)("ps", ["-axww", "-o", "pid=,args="])
  return stdout.split("\n").flatMap((line) => {
    const match = /^\s*(\d+)\s+(.*)$/.exec(line)
    return match ? [{ pid: Number(match[1]), command: match[2] }] : []
  })
}
