import { expect, test } from "bun:test"
import { windowsSystemProgram } from "./windows-system-program.js"

const root = "C:\\Windows"

test("a Windows system program is started from System32, not found by name", () => {
  expect(windowsSystemProgram("taskkill.exe", { platform: "win32", directory: root })).toBe(
    "C:\\Windows\\System32\\taskkill.exe",
  )
  expect(windowsSystemProgram("netstat.exe", { platform: "win32", directory: root })).toBe(
    "C:\\Windows\\System32\\netstat.exe",
  )
})

test("powershell lives in its own folder under System32", () => {
  expect(windowsSystemProgram("powershell.exe", { platform: "win32", directory: root })).toBe(
    "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
  )
})

test("explorer lives in the Windows folder itself", () => {
  expect(windowsSystemProgram("explorer.exe", { platform: "win32", directory: root })).toBe("C:\\Windows\\explorer.exe")
})

test("the directory that was read is the one used", () => {
  expect(windowsSystemProgram("schtasks.exe", { platform: "win32", directory: "D:\\WinNT" })).toBe(
    "D:\\WinNT\\System32\\schtasks.exe",
  )
})

test("other platforms keep the bare name and never read the directory", () => {
  expect(windowsSystemProgram("taskkill.exe", { platform: "linux" })).toBe("taskkill.exe")
  expect(windowsSystemProgram("powershell.exe", { platform: "darwin" })).toBe("powershell.exe")
})

test("a value that is not a plain program name is refused", () => {
  expect(() => windowsSystemProgram("..\\evil.exe", { platform: "win32", directory: root })).toThrow()
  expect(() => windowsSystemProgram("taskkill", { platform: "win32", directory: root })).toThrow()
})
