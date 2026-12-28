// Windows programs such as taskkill or powershell are started by their full path in the Windows folder. A bare name is
// looked up in the current folder first (CreateProcess searches the current directory before System32 unless
// NoDefaultCurrentDirectoryInExePath is set, and cross-spawn's `which` puts process.cwd() first on Windows), so a
// project folder could supply its own taskkill.exe. The folder comes from the kernel, never from an environment variable.
import path from "node:path"
import { windowsDirectory } from "#windows-directory"

export { windowsDirectory }

// Programs that do not live in System32. Keys are lower-case file names.
const folders: Readonly<Record<string, readonly string[]>> = {
  "explorer.exe": [],
  "powershell.exe": ["System32", "WindowsPowerShell", "v1.0"],
}

/**
 * The full path of a Windows system program, such as `taskkill.exe`. Off Windows the name is returned unchanged, so
 * callers can use it on every platform. `platform` and `directory` are injected by tests.
 */
export function windowsSystemProgram(
  file: string,
  options: { platform?: NodeJS.Platform; directory?: string } = {},
): string {
  if ((options.platform ?? process.platform) !== "win32") return file
  if (!/^[A-Za-z0-9_-]+\.exe$/i.test(file)) throw new Error(`not a Windows program name: ${file}`)
  const root = options.directory ?? windowsDirectory()
  return path.win32.join(root, ...(folders[file.toLowerCase()] ?? ["System32"]), file)
}
