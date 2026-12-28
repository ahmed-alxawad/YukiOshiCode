import { expect, test } from "bun:test"
import { warnSecretOutsideProfile } from "./win-private.js"

const home = "C:\\Users\\alice"

test("warns once for a secret file outside the Windows profile", () => {
  const lines: string[] = []
  const write = (text: string) => lines.push(text)
  const file = "D:\\projects\\repo\\.yukioshi\\mcp.json"
  expect(warnSecretOutsideProfile(file, { platform: "win32", home, write })).toBe(true)
  expect(warnSecretOutsideProfile(file, { platform: "win32", home, write })).toBe(false)
  expect(lines).toHaveLength(1)
  expect(lines[0]).toContain("D:\\projects\\repo\\.yukioshi\\mcp.json")
  expect(lines[0]).toContain("icacls")
})

test("does not warn for a file inside the user profile", () => {
  const lines: string[] = []
  const write = (text: string) => lines.push(text)
  expect(warnSecretOutsideProfile("C:\\Users\\alice\\.config\\yukioshi\\auth.json", { platform: "win32", home, write })).toBe(false)
  expect(warnSecretOutsideProfile("c:\\users\\ALICE\\data\\vault.json", { platform: "win32", home, write })).toBe(false)
  expect(lines).toHaveLength(0)
})

test("knows the profile by its short name too, and a link out of it", () => {
  const write = () => {}
  const real = (target: string) => target.replace("ALICE~1", "alice").replace("alice\\out", "public")
  const check = (file: string) => warnSecretOutsideProfile(file, { platform: "win32", home, write, real })
  expect(check("C:\\Users\\ALICE~1\\AppData\\short.json")).toBe(false)
  expect(check("C:\\Users\\alice\\out\\linked.json")).toBe(true)
})

test("warns for a sibling folder whose name starts like the profile", () => {
  const lines: string[] = []
  const write = (text: string) => lines.push(text)
  expect(warnSecretOutsideProfile("C:\\Users\\alice2\\auth.json", { platform: "win32", home, write })).toBe(true)
  expect(lines).toHaveLength(1)
})

test("does nothing on other platforms", () => {
  const lines: string[] = []
  const write = (text: string) => lines.push(text)
  expect(warnSecretOutsideProfile("/srv/project/mcp.json", { platform: "linux", home, write })).toBe(false)
  expect(warnSecretOutsideProfile("/srv/project/mcp.json", { platform: "darwin", home, write })).toBe(false)
  expect(lines).toHaveLength(0)
})
