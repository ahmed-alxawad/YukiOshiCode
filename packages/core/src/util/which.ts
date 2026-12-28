import path from "path"
import { lstatSync, existsSync } from "fs"
import { findProgram, hasFolder } from "@yukioshi/util/path-program"

// PATH only: the current folder is never searched, on Windows or elsewhere. A name with a folder part is returned
// when that file exists.
export function which(cmd: string, env?: NodeJS.ProcessEnv, bin?: string) {
  if (hasFolder(cmd)) return existsSync(cmd) ? cmd : null
  const base = env?.PATH ?? env?.Path ?? process.env.PATH ?? process.env.Path ?? ""
  const full = base && bin ? base + path.delimiter + bin : base || bin || ""
  return findProgram(cmd, {
    env: { PATH: full, PATHEXT: env?.PATHEXT ?? env?.PathExt ?? process.env.PATHEXT ?? process.env.PathExt },
  })
}

// Microsoft Store apps, such as PowerShell 7, put app execution aliases in WindowsApps on PATH. They launch like
// any executable, but stat rejects them with EACCES, so the PATH search above does not return them without the
// reparse-point check here.
export function isAppExecutionAlias(file: string) {
  return (
    process.platform === "win32" &&
    lstatSync(file, { throwIfNoEntry: false })?.isSymbolicLink() === true &&
    existsSync(file)
  )
}
