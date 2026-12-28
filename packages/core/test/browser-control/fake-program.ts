import { chmodSync, copyFileSync, linkSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"

// The fake yukioshi-browser program of the browser-control tests: a test gives the program's script, and the program
// runs it. Two forms:
// - Script (POSIX default): the script itself, behind a shebang line that starts the test runtime.
// - Compiled: a real program that Windows can start, named yukioshi-browser.exe. It is compiled once per test run with
//   `bun build --compile`; it runs the script in fake.js next to it, so each test writes its own script beside a copy
//   (a hard link where possible) of the program. Windows always uses this form. On other systems set
//   YUKIOSHI_TEST_COMPILED_FAKE=1 to run the compiled form there too.

/** The program's file name on this system: the name PATH lookup and the product's own search use. */
export const PROGRAM_NAME = process.platform === "win32" ? "yukioshi-browser.exe" : "yukioshi-browser"

const compiledForm = () => process.platform === "win32" || process.env.YUKIOSHI_TEST_COMPILED_FAKE === "1"

// Loads the script that sits next to the compiled program. The program's arguments are its own, as for a script.
const LAUNCHER = `import path from "node:path"
import { pathToFileURL } from "node:url"
await import(pathToFileURL(path.join(path.dirname(process.execPath), "fake.js")).href)
`

let compiled: string | undefined

// Compiled once per test run; the folder is removed when the test process exits.
function compiledProgram(): string {
  if (compiled !== undefined) return compiled
  const folder = mkdtempSync(path.join(tmpdir(), "yukioshi-fake-browser-build-"))
  const launcher = path.join(folder, "launcher.ts")
  const out = path.join(folder, PROGRAM_NAME)
  writeFileSync(launcher, LAUNCHER)
  const result = Bun.spawnSync([process.execPath, "build", launcher, "--compile", "--outfile", out], {
    stdout: "pipe",
    stderr: "pipe",
  })
  if (result.exitCode !== 0) throw new Error(`bun build --compile of the fake browser failed: ${result.stderr.toString()}`)
  // On Windows a program still running can hold its file; the system's temporary folder is cleared by other means.
  process.on("exit", () => {
    try {
      rmSync(folder, { recursive: true, force: true })
    } catch {}
  })
  compiled = out
  return out
}

/** A new folder for one fake program. */
export const fakeFolder = (): string => mkdtempSync(path.join(tmpdir(), "yukioshi-fake-browser-"))

/** Writes the fake program with `script` into `folder` (a new one by default) and returns the program's path. */
export function writeFakeProgram(script: string, folder: string = fakeFolder()): string {
  const program = path.join(folder, PROGRAM_NAME)
  if (!compiledForm()) {
    writeFileSync(program, `#!${process.execPath}\n${script}`)
    chmodSync(program, 0o755)
    return program
  }
  const source = compiledProgram()
  try {
    linkSync(source, program)
  } catch {
    copyFileSync(source, program)
  }
  writeFileSync(path.join(folder, "fake.js"), script)
  return program
}
