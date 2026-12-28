// System scheduler integration (crontab on Linux, launchd on macOS, schtasks on Windows).
// Manages the designated "# BEGIN yukioshi schedule" ... "# END yukioshi schedule" block.

import path from "path"
import os from "os"
import fs from "fs/promises"
import { existsSync } from "fs"
import type { ScheduleJob } from "./store.js"
import { Global } from "@yukioshi/util/global"
import { cronToTaskXml, launcherScript, schtasksDeleteArgs } from "./windows.js"
import { syncLaunchdSchedule, type LaunchctlRunner } from "./launchd.js"
import { childEnvironment } from "@yukioshi/util/child-env"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"

export const CRON_BLOCK_START = "# BEGIN yukioshi schedule"
export const CRON_BLOCK_END = "# END yukioshi schedule"

export function getYukioshiBinary(): string {
  if (process.env.YUKIOSHI_BINARY_PATH) {
    return path.resolve(process.env.YUKIOSHI_BINARY_PATH)
  }
  if (process.execPath.includes("yukioshi")) {
    return path.resolve(process.execPath)
  }
  if (process.argv[1]) {
    const devBin = path.resolve(path.dirname(process.argv[1]), "../bin/yukioshi-dev")
    if (existsSync(devBin)) {
      return devBin
    }
    const relBin = path.resolve(path.dirname(process.argv[1]), "../bin/yukioshi")
    if (existsSync(relBin)) {
      return relBin
    }
    return path.resolve(process.argv[1])
  }
  return process.execPath
}

/**
 * Settings that tell YukiOshi where its config and data live. Cron starts jobs with almost no environment,
 * so when they are set they are written into the job's line; without them a scheduled run would look in
 * the default folders and not find its own jobs or config. Secrets (API keys) are never copied.
 */
export const CARRIED_ENV = [
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_STATE_HOME",
  "XDG_CACHE_HOME",
  "YUKIOSHI_CONFIG",
  "YUKIOSHI_CONFIG_DIR",
] as const

export function carriedEnv(env: Record<string, string | undefined> = process.env): Record<string, string> {
  return Object.fromEntries(CARRIED_ENV.flatMap((name) => (env[name] ? [[name, env[name]!]] : [])))
}

/** A double-quoted value for a crontab line: shell-escaped, and `%` escaped because cron treats it as a newline. */
export function cronQuote(value: string) {
  if (/[\r\n]/.test(value)) {
    throw new Error(`Cannot quote value containing newline in crontab: ${JSON.stringify(value)}`)
  }
  return `"${value.replace(/[\\"$`]/g, "\\$&").replace(/%/g, "\\%")}"`
}

export function buildCronLine(
  job: ScheduleJob,
  binaryPath: string,
  home: string,
  pathEnv: string,
  extraEnv: Record<string, string> = {},
): string {
  if (!job.id || !/^[a-zA-Z0-9_-]+$/.test(job.id)) {
    throw new Error(`Invalid job ID for crontab line: "${job.id}"`)
  }
  if (/[\r\n]/.test(job.cron)) {
    throw new Error(`Invalid cron expression containing newline: "${job.cron}"`)
  }
  for (const name of Object.keys(extraEnv)) {
    if (!/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(name)) {
      throw new Error(`Invalid environment variable name in crontab: "${name}"`)
    }
  }
  const extra = Object.entries(extraEnv).map(([name, value]) => ` ${name}=${cronQuote(value)}`)
  return `${job.cron} HOME=${cronQuote(home)} PATH=${cronQuote(pathEnv)}${extra.join("")} ${cronQuote(binaryPath)} schedule run ${job.id}`
}

/**
 * Pure function to insert, update, or remove the yukioshi schedule block in a crontab string.
 * Preserves all other lines, comments, and empty lines exactly.
 */
export function updateCrontabBlock(
  existingCrontab: string,
  jobs: ScheduleJob[],
  binaryPath: string,
  home: string,
  pathEnv: string,
  extraEnv: Record<string, string> = {},
): string {
  const enabledJobs = jobs.filter((j) => j.enabled)
  const blockRegex = /(?:^|\n)# BEGIN yukioshi schedule\r?\n[\s\S]*?\r?\n# END yukioshi schedule(?:\r?\n|$)/

  if (enabledJobs.length === 0) {
    // Remove block if present
    if (blockRegex.test(existingCrontab)) {
      const removed = existingCrontab.replace(blockRegex, "\n")
      // Normalize multiple consecutive blank lines at the replacement site
      const cleaned = removed.replace(/\n{3,}/g, "\n\n").trimEnd()
      return cleaned.length > 0 ? `${cleaned}\n` : ""
    }
    return existingCrontab
  }

  const lines = enabledJobs.map((j) => buildCronLine(j, binaryPath, home, pathEnv, extraEnv))
  const newBlock = `${CRON_BLOCK_START}\n${lines.join("\n")}\n${CRON_BLOCK_END}`

  if (blockRegex.test(existingCrontab)) {
    // Replace existing block
    return existingCrontab.replace(blockRegex, (match) => {
      const leadingNewline = match.startsWith("\n") ? "\n" : ""
      return `${leadingNewline}${newBlock}\n`
    })
  }

  // Append new block
  const trimmed = existingCrontab.trimEnd()
  if (trimmed.length > 0) {
    return `${trimmed}\n\n${newBlock}\n`
  }
  return `${newBlock}\n`
}

export async function readCrontab(): Promise<string> {
  // Test hook: read from fake crontab file if configured
  if (process.env.YUKIOSHI_CRONTAB) {
    if (existsSync(process.env.YUKIOSHI_CRONTAB)) {
      return await fs.readFile(process.env.YUKIOSHI_CRONTAB, "utf8")
    }
    return ""
  }

  try {
    const proc = Bun.spawn(["crontab", "-l"], { env: childEnvironment(),
      stdout: "pipe",
      stderr: "pipe",
    })
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(proc.stdout).text(),
      new Response(proc.stderr).text(),
      proc.exited,
    ])

    if (exitCode === 0) {
      return stdout
    }

    const errText = stderr.trim()
    // "no crontab for <user>" is a normal empty state
    if (errText.includes("no crontab for")) {
      return ""
    }

    if (errText.includes("not allowed to access to (crontab) because of pam configuration")) {
      throw new Error(
        `crontab is not accessible in this environment (PAM restricted): ${errText}. Run yukioshi outside the container/sandbox or verify crontab permissions.`,
      )
    }

    throw new Error(`Failed to read crontab (exit ${exitCode}): ${errText}`)
  } catch (err: any) {
    if (err.code === "ENOENT" || err.message?.includes("ENOENT")) {
      throw new Error("crontab command not found; install cron to use scheduled tasks")
    }
    throw err
  }
}

/** `program` lets a test pass a stand-in: `crontab -r` deletes the whole schedule of the user. */
export async function writeCrontab(content: string, program = "crontab"): Promise<void> {
  // Test hook: write to fake crontab file if configured
  if (process.env.YUKIOSHI_CRONTAB) {
    const parentDir = path.dirname(process.env.YUKIOSHI_CRONTAB)
    await fs.mkdir(parentDir, { recursive: true })
    await fs.writeFile(process.env.YUKIOSHI_CRONTAB, content, "utf8")
    return
  }

  try {
    if (!content.trim()) {
      // Empty content: remove crontab cleanly
      const proc = Bun.spawn([program, "-r"], { env: childEnvironment(),
        stdout: "pipe",
        stderr: "pipe",
      })
      const [exitCode, stderr] = await Promise.all([proc.exited, new Response(proc.stderr).text()])
      // A user without any crontab has nothing to remove, which is the state we want.
      if (exitCode !== 0 && !stderr.includes("no crontab for")) {
        throw new Error(`Failed to remove crontab (exit ${exitCode}): ${stderr.trim()}`)
      }
      return
    }

    const proc = Bun.spawn([program, "-"], { env: childEnvironment(),
      stdin: "pipe",
      stdout: "pipe",
      stderr: "pipe",
    })
    proc.stdin.write(content)
    proc.stdin.end()

    const [stderr, exitCode] = await Promise.all([
      new Response(proc.stderr).text(),
      proc.exited,
    ])

    if (exitCode !== 0) {
      throw new Error(`Failed to update crontab (exit ${exitCode}): ${stderr.trim()}`)
    }
  } catch (err: any) {
    if (err.code === "ENOENT" || err.message?.includes("ENOENT")) {
      throw new Error("crontab command not found; install cron to use scheduled tasks")
    }
    throw err
  }
}

/**
 * A warning to show when a job is added, for platforms where the system scheduler has limits the user would
 * not expect.
 */
export function schedulerWarning(platform: NodeJS.Platform = process.platform): string | undefined {
  if (platform !== "darwin") return undefined
  return [
    "Warning: on macOS, scheduled jobs run through launchd:",
    "  - the YukiOshi binary may need Full Disk Access to read ~/Documents, ~/Desktop or ~/Downloads (System Settings > Privacy & Security).",
    "  - calendar jobs missed while the Mac is asleep run after wake.",
    "  - Keychain access still depends on an active user login session and an unlocked login Keychain.",
  ].join("\n")
}

export interface SystemScheduleOptions {
  platform?: NodeJS.Platform
  launchctl?: LaunchctlRunner
}

async function syncCronSchedule(
  jobs: ScheduleJob[],
  binary: string,
  home: string,
  pathEnv: string,
  env: Record<string, string>,
): Promise<void> {
  const existing = await readCrontab()
  const updated = updateCrontabBlock(existing, jobs, binary, home, pathEnv, env)
  if (updated !== existing) await writeCrontab(updated)
}

/**
 * Synchronizes the list of configured jobs with the host system's scheduler:
 * - On Linux: updates the "# BEGIN yukioshi schedule" block in crontab.
 * - On macOS: creates one LaunchAgent per enabled job, falling back to the crontab block if launchd cannot
 *   safely represent or install the schedule.
 * - On Windows: creates or deletes tasks in Task Scheduler via schtasks.exe.
 */
// A missing task is already deleted. schtasks words that differently in every language, so the task list
// decides. A list that cannot be read is treated as "still there", so the failure is reported.
async function deleteWindowsTask(id: string): Promise<void> {
  const proc = Bun.spawn([windowsSystemProgram("schtasks.exe"), ...schtasksDeleteArgs(id)], { env: childEnvironment(), stdout: "pipe", stderr: "pipe" })
  const [stderr, exitCode] = await Promise.all([new Response(proc.stderr).text(), proc.exited])
  if (exitCode === 0 || !(await windowsTaskListed(id))) return
  throw new Error(`schtasks could not delete job ${id}: ${stderr.trim()}`)
}

async function windowsTaskListed(id: string): Promise<boolean> {
  const proc = Bun.spawn([windowsSystemProgram("schtasks.exe"), "/Query", "/FO", "CSV", "/NH"], { env: childEnvironment(), stdout: "pipe", stderr: "ignore" })
  const [stdout, exitCode] = await Promise.all([new Response(proc.stdout).text(), proc.exited])
  if (exitCode !== 0) return true
  return stdout.toLowerCase().includes(`\\yukioshi\\${id.toLowerCase()}"`)
}

export async function syncSystemSchedule(jobs: ScheduleJob[], options: SystemScheduleOptions = {}): Promise<void> {
  const platform = options.platform ?? process.platform
  if (platform === "win32") {
    const binary = getYukioshiBinary()
    for (const job of jobs) {
      if (job.enabled) {
        // The long command (binary plus carried settings) lives in a launcher script, so the registered task
        // command stays short; Task Scheduler rejects commands over 261 characters.
        const env = carriedEnv()
        const launcher = path.join(Global.Path.state, "schedule", job.id, "run.cmd")
        const xml = cronToTaskXml(job.id, job.cron, binary, env, launcher)
        await fs.mkdir(path.dirname(launcher), { recursive: true })
        await fs.writeFile(launcher, launcherScript(job.id, binary, env))
        const file = path.join(os.tmpdir(), `yukioshi-task-${process.pid}-${job.id}.xml`)
        // Task Scheduler reads UTF-16 with a byte order mark.
        await fs.writeFile(file, Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(xml, "utf16le")]))
        try {
          const proc = Bun.spawn([windowsSystemProgram("schtasks.exe"), "/Create", "/TN", `YukiOshi\\${job.id}`, "/XML", file, "/F"], { env: childEnvironment(),
            stdout: "pipe",
            stderr: "pipe",
          })
          const [stderr, exitCode] = await Promise.all([new Response(proc.stderr).text(), proc.exited])
          if (exitCode !== 0) {
            throw new Error(`schtasks failed for job ${job.id}: ${stderr.trim()}`)
          }
        } finally {
          await fs.rm(file, { force: true })
        }
      } else {
        await deleteWindowsTask(job.id)
      }
    }
    return
  }

  const env = carriedEnv()
  const binary = getYukioshiBinary()
  const home = process.env.YUKIOSHI_TEST_HOME ?? process.env.HOME ?? os.homedir()
  const pathEnv = process.env.PATH ?? ""

  if (platform === "darwin") {
    try {
      await syncLaunchdSchedule(jobs, { binary, home, pathEnv, env, launchctl: options.launchctl })
    } catch {
      await syncCronSchedule(jobs, binary, home, pathEnv, env)
      return
    }

    // A successful LaunchAgent sync replaces the legacy macOS cron block, including after job removal.
    await syncCronSchedule([], binary, home, pathEnv, env)
    return
  }

  await syncCronSchedule(jobs, binary, home, pathEnv, env)
}
