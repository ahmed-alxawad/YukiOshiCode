// Runs only in the Windows CI job (.github/workflows/windows-targeted.yml); it is skipped everywhere else, and no local
// run of it has been made on Windows. The stand-ins are copies of the running Bun executable, named git.exe and
// taskkill.exe, and they sit in the current folder. Bun answers `--version` with its own version, so a stand-in that
// ran would print that instead of git's or taskkill's output. Nothing here writes outside a temporary folder.
import { expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import launch from "cross-spawn"
import { programFile } from "./path-program.js"
import { windowsDirectory, windowsSystemProgram } from "./windows-system-program.js"

test.skipIf(process.platform !== "win32")(
  "PATH programs are started, never the stand-ins in the current folder",
  () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "path-program-"))
    const previous = process.cwd()
    try {
      for (const name of ["git.exe", "taskkill.exe"]) fs.copyFileSync(process.execPath, path.join(dir, name))
      fs.writeFileSync(path.join(dir, "build.bat"), "@echo off\r\necho built-by-project\r\n")
      process.chdir(dir)

      // The same resolution and spawn that the spawner and the raw spawns use.
      const git = programFile("git")
      expect(path.win32.dirname(git).toLowerCase()).not.toBe(dir.toLowerCase())
      const version = launch.sync(git, ["--version"], { cwd: dir, encoding: "utf8" })
      expect(version.stdout).toMatch(/^git version/)

      const taskkill = programFile("taskkill.exe")
      expect(path.win32.dirname(taskkill).toLowerCase()).toBe(
        path.win32.join(windowsDirectory(), "System32").toLowerCase(),
      )
      const help = launch.sync(taskkill, ["/?"], { cwd: dir, encoding: "utf8" })
      expect(help.stdout).toMatch(/TASKKILL/)

      // A project's own batch file, called by name from the shell, still runs (the shell is not changed).
      const shell = launch.sync(windowsSystemProgram("cmd.exe"), ["/d", "/c", "build.bat"], {
        cwd: dir,
        encoding: "utf8",
      })
      expect(shell.stdout).toContain("built-by-project")
    } finally {
      process.chdir(previous)
      fs.rmSync(dir, { recursive: true, force: true })
    }
  },
)
