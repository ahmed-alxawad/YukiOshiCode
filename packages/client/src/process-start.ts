import { execFile } from "node:child_process"
import { readFile } from "node:fs/promises"
import { join } from "node:path"

const COMMAND_TIMEOUT = 5_000

/**
 * A text that no other process with the same pid has, now or after a restart of the computer. Unlike a time it stays
 * the same when the clock is set. Undefined on Windows, where asking takes about half a second, and when unknown.
 */
export async function startMark(pid: number) {
  if (process.platform === "win32") return undefined
  const read =
    process.platform === "linux"
      ? Promise.all([readFile("/proc/sys/kernel/random/boot_id", "utf8"), linuxTicks(pid)]).then(
          ([boot, ticks]) => `${boot.trim()}:${ticks}`,
        )
      : macStart(pid)
  return (await read.catch(() => "")) || undefined
}

/** When a process started, in milliseconds since 1970, or undefined when the system does not tell. */
export async function startTime(pid: number) {
  const time = await readStartTime(pid)
  return Number.isFinite(time) ? time : undefined
}

async function readStartTime(pid: number) {
  if (process.platform === "linux") {
    const [ticks, system] = await Promise.all([linuxTicks(pid), readFile("/proc/stat", "utf8")])
    const boot = Number(system.match(/^btime (\d+)$/m)?.[1])
    return boot * 1000 + ticks * 10
  }
  if (process.platform === "win32") {
    const root = process.env["SystemRoot"] ?? "C:\\Windows"
    const script = `([DateTimeOffset](Get-Process -Id ${pid}).StartTime).ToUnixTimeMilliseconds()`
    return Number.parseInt(
      await output(join(root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"), [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
      ]),
      10,
    )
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

function output(command: string, args: string[]) {
  return new Promise<string>((resolve, reject) => {
    const env = { SystemRoot: process.env["SystemRoot"], LC_ALL: "C", TZ: "UTC" }
    execFile(command, args, { env, timeout: COMMAND_TIMEOUT, windowsHide: true }, (error, stdout) =>
      error ? reject(error) : resolve(stdout),
    )
  })
}
