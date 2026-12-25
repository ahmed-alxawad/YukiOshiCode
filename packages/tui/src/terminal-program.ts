import type { CliRenderer } from "@opentui/core"
import { spawn } from "node:child_process"
import type { Stream } from "node:stream"

export type ProgramStdio = "inherit" | "pipe" | "ignore" | number | Stream

export type ProgramExit = { code: number | null; signal: NodeJS.Signals | null }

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
  input.renderer.suspend()
  input.renderer.currentRenderBuffer.clear()
  // Ctrl+C goes to the program in the foreground, not to the TUI that is waiting for it.
  const ignoreInterrupt = () => {}
  process.on("SIGINT", ignoreInterrupt)
  try {
    return await new Promise<ProgramExit>((resolve, reject) => {
      const child = spawn(input.command, input.args, {
        cwd: input.cwd,
        stdio: [input.stdin ?? "inherit", "inherit", "inherit"],
        shell: process.platform === "win32",
      })
      child.on("error", reject)
      child.on("exit", (code, signal) => resolve({ code, signal }))
    })
  } finally {
    process.off("SIGINT", ignoreInterrupt)
    input.renderer.currentRenderBuffer.clear()
    input.renderer.resume()
    input.renderer.requestRender()
  }
}
