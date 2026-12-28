import type { CliRenderer } from "@opentui/core"
import { spawn } from "node:child_process"
import { childEnvironment } from "@yukioshi/util/child-env"
import type { Stream } from "node:stream"
import { statSync } from "node:fs"
import path from "node:path"

export type ProgramStdio = "inherit" | "pipe" | "ignore" | number | Stream

export type ProgramExit = { code: number | null; signal: NodeJS.Signals | null }

/**
 * Whether a program can be found, so that it can be started. On Windows the program is run through a shell,
 * and the shell reports a missing program as an ordinary exit (exit 1, "The system cannot find the path
 * specified"), not as a start error. So on Windows the program is looked up first, the way the shell would
 * look it up: as a path, or on PATH, with each extension in PATHEXT.
 */
export function programFound(
  command: string,
  options: { cwd?: string; platform?: NodeJS.Platform; env?: NodeJS.ProcessEnv } = {},
): boolean {
  const platform = options.platform ?? process.platform
  if (platform !== "win32") return true
  const env = options.env ?? process.env
  const cwd = options.cwd ?? process.cwd()
  const names = path.extname(command) ? [command] : [command, ...(env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean).map((ext) => command + ext)]
  const hasDir = /[\\/]/.test(command) || path.isAbsolute(command)
  const dirs = hasDir ? [""] : (env.PATH ?? "").split(path.delimiter).filter(Boolean)
  return dirs.some((dir) =>
    names.some((name) => {
      try {
        return statSync(path.resolve(cwd, dir, name)).isFile()
      } catch {
        return false
      }
    }),
  )
}

/**
 * Gives the terminal to a program until it exits, then takes it back. The screen
 * is restored even when the program cannot start, so the caller only sees the error.
 */
export async function runInTerminal(input: {
  renderer: CliRenderer
  command: string
  args: string[]
  cwd: string
  stdin?: ProgramStdio
}): Promise<ProgramExit> {
  // Both calls are awaited, as the external editor does: the renderer can only be resumed once the
  // suspension is done, and its buffer can only be drawn into while a frame is being made. Touching
  // the buffer here threw before the program started, and left the renderer suspended, so no error showed.
  await input.renderer.suspend()
  // Ctrl+C goes to the program in the foreground, not to the TUI that is waiting for it.
  const ignoreInterrupt = () => {}
  process.on("SIGINT", ignoreInterrupt)
  try {
    if (process.platform === "win32" && !programFound(input.command, { cwd: input.cwd })) {
      throw Object.assign(new Error(`${input.command} was not found, so it cannot start`), { code: "ENOENT" })
    }
    return await new Promise<ProgramExit>((resolve, reject) => {
      const child = spawn(input.command, input.args, {
        cwd: input.cwd,
        stdio: [input.stdin ?? "inherit", "inherit", "inherit"],
        shell: process.platform === "win32",
        env: childEnvironment(),
      })
      child.on("error", reject)
      child.on("exit", (code, signal) => resolve({ code, signal }))
    })
  } finally {
    process.off("SIGINT", ignoreInterrupt)
    await input.renderer.resume()
    input.renderer.requestRender()
  }
}
