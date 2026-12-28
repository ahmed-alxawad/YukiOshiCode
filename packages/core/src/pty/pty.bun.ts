import { dlopen } from "bun:ffi"
import { spawn } from "bun-pty"
import { childEnvironment, OWN_SECRET_VARIABLES } from "@yukioshi/util/child-env"
import { which } from "../util/which.js"
import type { Opts, Proc } from "./pty.js"

export type { Disp, Exit, Opts, Proc } from "./pty.js"

if (process.platform === "win32") {
  const library = dlopen("kernel32.dll", {
    SetConsoleCtrlHandler: { args: ["ptr", "i32"], returns: "i32" },
    GetLastError: { args: [], returns: "u32" },
  })
  try {
    // Detached servers start with Ctrl+C ignored, and ConPTY shells inherit it.
    // Clear that attribute once before spawning shells; keep registered handlers.
    if (library.symbols.SetConsoleCtrlHandler(null, 0) === 0)
      throw new Error(`Failed to enable PTY Ctrl+C handling: Windows error ${library.symbols.GetLastError()}`)
  } finally {
    library.close()
  }
}

/**
 * bun-pty adds this process's whole environment to `opts.env` and has no way to turn that off, so what the caller left
 * out, our own passwords included, has to be taken away again. Our names are always listed: the library reads the
 * environment the process started with, which can hold a name that was deleted from `process.env` since.
 */
export function withoutInherited(file: string, args: string[], opts: Opts, platform = process.platform) {
  const same = (name: string) => (platform === "win32" ? name.toUpperCase() : name)
  const env = opts.env ?? childEnvironment()
  const wanted = new Set(Object.keys(env).map(same))
  const inherited = [...new Set([...Object.keys(process.env), ...OWN_SECRET_VARIABLES])].filter(
    (name) => !wanted.has(same(name)),
  )
  // Windows has no `env` program. An empty value still replaces the inherited one.
  if (platform === "win32")
    return {
      file,
      args,
      opts: { ...opts, env: { ...env, ...Object.fromEntries(inherited.map((name) => [name, ""])) } },
    }
  // A program that does not exist is a start error, as without the wrapper: `env` would only exit with 127 in the terminal.
  if (!which(file, env)) throw new Error(`spawn ${file} ENOENT: no such program on the PATH of the terminal`)
  // `env` replaces itself with the program, so the process id and the signals stay the program's own.
  return {
    file: "/usr/bin/env",
    args: [...inherited.flatMap((name) => ["-u", name]), file, ...args],
    opts: { ...opts, env },
  }
}

function spawnPty(file: string, args: string[], options: Opts): Proc {
  const start = withoutInherited(file, args, options)
  const pty = spawn(start.file, start.args, start.opts)
  return {
    pid: pty.pid,
    onData(listener) {
      return pty.onData(listener)
    },
    onExit(listener) {
      return pty.onExit(listener)
    },
    write(data) {
      pty.write(data)
    },
    resize(cols, rows) {
      pty.resize(cols, rows)
    },
    kill(signal) {
      pty.kill(signal)
    },
  }
}

export { spawnPty as spawn }
