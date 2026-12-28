import { describe, expect, test } from "bun:test"
import { ShellSelect } from "@yukioshi/core/shell/select"

// Windows paths are checked with the win32 path rules, so these run on every system.
describe("Git Bash next to git.exe", () => {
  for (const git of [
    "C:\\Program Files\\Git\\cmd\\git.exe",
    "C:\\Program Files\\Git\\bin\\git.exe",
    "C:\\Program Files\\Git\\mingw64\\bin\\git.exe",
    "C:\\Program Files\\Git\\mingw32\\bin\\git.exe",
    "C:\\Program Files\\Git\\clangarm64\\bin\\git.exe",
    "C:\\Program Files\\Git\\usr\\bin\\git.exe",
  ])
    test(`is found from ${git}`, () => {
      expect(ShellSelect.gitBashCandidates(git)).toEqual(["C:\\Program Files\\Git\\bin\\bash.exe"])
    })
})

describe("the Linux launcher of Windows", () => {
  test("is never taken for Git Bash", () => {
    expect(ShellSelect.wslLauncher("C:\\Windows\\System32\\bash.exe")).toBe(true)
    expect(ShellSelect.wslLauncher("C:\\WINDOWS\\Sysnative\\bash.exe")).toBe(true)
    expect(ShellSelect.wslLauncher("C:\\Users\\a\\AppData\\Local\\Microsoft\\WindowsApps\\bash.exe")).toBe(true)
    expect(ShellSelect.wslLauncher("C:\\Program Files\\Git\\bin\\bash.exe")).toBe(false)
    expect(ShellSelect.wslLauncher("C:\\msys64\\usr\\bin\\bash.exe")).toBe(false)
  })
})

describe("a configured shell that is not there", () => {
  test("is reported as missing", () => {
    expect(ShellSelect.missing("yukioshi-no-such-shell")).toBe("yukioshi-no-such-shell")
    expect(ShellSelect.missing(process.execPath)).toBeUndefined()
  })
})
