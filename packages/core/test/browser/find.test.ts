import { describe, expect, test } from "bun:test"
import path from "node:path"
import { findBrowser, hasNpx, type Deps } from "../../src/browser/find"

function fakeDeps(present: string[], overrides: Partial<Deps> = {}): Deps {
  const files = new Set(present)
  return {
    platform: "linux",
    env: {},
    exists: (file) => files.has(file),
    which: () => undefined,
    ...overrides,
  }
}

describe("findBrowser on Linux", () => {
  test("finds Brave by its command name on PATH", () => {
    const deps = fakeDeps([], { which: (name) => (name === "brave-browser" ? "/usr/bin/brave-browser" : undefined) })
    expect(findBrowser("brave", deps)).toEqual({ engine: "brave", path: "/usr/bin/brave-browser" })
  })

  test("finds Brave in /usr/sbin when it is not on PATH", () => {
    const deps = fakeDeps(["/usr/sbin/brave-browser"])
    expect(findBrowser("brave", deps)).toEqual({ engine: "brave", path: "/usr/sbin/brave-browser" })
  })

  test("finds Chrome, Chromium and Edge in their usual places", () => {
    expect(findBrowser("chrome", fakeDeps(["/opt/google/chrome/chrome"]))?.path).toBe("/opt/google/chrome/chrome")
    expect(findBrowser("chromium", fakeDeps(["/usr/bin/chromium"]))?.path).toBe("/usr/bin/chromium")
    expect(findBrowser("msedge", fakeDeps(["/opt/microsoft/msedge/msedge"]))?.path).toBe("/opt/microsoft/msedge/msedge")
  })

  test("without an engine, uses the first one found in the order Brave, Chrome, Chromium, Edge", () => {
    const deps = fakeDeps(["/opt/microsoft/msedge/msedge", "/usr/bin/chromium", "/opt/google/chrome/chrome"])
    expect(findBrowser(undefined, deps)).toEqual({ engine: "chrome", path: "/opt/google/chrome/chrome" })
  })

  test("with an engine, never falls back to another browser", () => {
    expect(findBrowser("chrome", fakeDeps(["/usr/sbin/brave-browser"]))).toBeUndefined()
  })

  test("returns undefined when no browser is installed", () => {
    expect(findBrowser(undefined, fakeDeps([]))).toBeUndefined()
  })
})

describe("findBrowser on macOS and Windows", () => {
  test("finds Brave in the application folder on macOS", () => {
    const file = "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"
    expect(findBrowser("brave", fakeDeps([file], { platform: "darwin" }))).toEqual({ engine: "brave", path: file })
  })

  test("finds Edge in the Windows program folders", () => {
    const env = { "PROGRAMFILES(X86)": "C:\\Program Files (x86)" }
    const file = path.win32.join("C:\\Program Files (x86)", "Microsoft", "Edge", "Application", "msedge.exe")
    const found = findBrowser("msedge", fakeDeps([file], { platform: "win32", env }))
    expect(found).toEqual({ engine: "msedge", path: file })
  })

  test("finds Brave in the per-user install folder on Windows", () => {
    const env = { LOCALAPPDATA: "C:\\Users\\me\\AppData\\Local" }
    const file = path.win32.join(env.LOCALAPPDATA, "BraveSoftware", "Brave-Browser", "Application", "brave.exe")
    expect(findBrowser("brave", fakeDeps([file], { platform: "win32", env }))?.path).toBe(file)
  })
})

describe("hasNpx", () => {
  test("is true only when npx is on PATH", () => {
    expect(hasNpx(fakeDeps([], { which: (name) => (name === "npx" ? "/usr/bin/npx" : undefined) }))).toBe(true)
    expect(hasNpx(fakeDeps([]))).toBe(false)
  })
})
