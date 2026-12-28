import { execFile } from "node:child_process"
import { readFile } from "node:fs/promises"
import { join } from "node:path"

const COMMAND_TIMEOUT = 5_000

/**
 * A text that tells a process from another one that has the same pid later. On Linux and macOS it is the exact start,
 * which no other process has, and which stays the same when the clock is set. Windows tells the start only through
 * PowerShell, which takes seconds to load, so there it is the program's file name. Undefined when unknown.
 */
export async function processMark(pid: number) {
  const read =
    process.platform === "linux"
      ? Promise.all([readFile("/proc/sys/kernel/random/boot_id", "utf8"), linuxTicks(pid)]).then(
          ([boot, ticks]) => `${boot.trim()}:${ticks}`,
        )
      : process.platform === "win32"
        ? windowsProgram(pid)
        : macStart(pid)
  return (await read.catch(() => "")) || undefined
}

/** When a process started, in milliseconds since 1970, or undefined when the system does not tell quickly. */
export async function startTime(pid: number) {
  const time = await readStartTime(pid)
  return Number.isFinite(time) ? time : undefined
}

async function readStartTime(pid: number) {
  if (process.platform === "win32") return NaN
  if (process.platform === "linux") {
    const [ticks, system] = await Promise.all([linuxTicks(pid), readFile("/proc/stat", "utf8")])
    const boot = Number(system.match(/^btime (\d+)$/m)?.[1])
    return boot * 1000 + ticks * 10
  }
  return Date.parse(`${await macStart(pid)} UTC`)
}

/** The start of a process in 1/100 s since the computer started. */
async function linuxTicks(pid: number) {
  const stat = await readFile(`/proc/${pid}/stat`, "utf8")
  // The program name in parentheses may contain spaces; the start is field 22.
  return Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[19])
}

async function macStart(pid: number) {
  return (await output("/bin/ps", ["-o", "lstart=", "-p", String(pid)])).trim()
}

async function windowsProgram(pid: number) {
  const tasklist = join(process.env["SystemRoot"] ?? "C:\\Windows", "System32", "tasklist.exe")
  // A row is `"name.exe","123",...`. Without such a process the answer is a sentence, which has no pid column.
  const text = await output(tasklist, ["/FI", `PID eq ${pid}`, "/FO", "CSV", "/NH"])
  return text.match(new RegExp(`^"([^"]+)","${pid}",`, "m"))?.[1]?.toLowerCase() ?? ""
}

function output(command: string, args: string[]) {
  return new Promise<string>((resolve, reject) => {
    const env = { SystemRoot: process.env["SystemRoot"], LC_ALL: "C", TZ: "UTC" }
    execFile(command, args, { env, timeout: COMMAND_TIMEOUT, windowsHide: true }, (error, stdout) =>
      error ? reject(error) : resolve(stdout),
    )
  })
}
