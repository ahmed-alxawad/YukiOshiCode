import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Schema } from "effect"
import { Global } from "../../src/global"
import { ConfigBrowserV1 } from "../../src/v1/config/browser"
import type { Deps } from "../../src/browser/find"

const BRAVE = "/usr/sbin/brave-browser"
const BLOCKED = ConfigBrowserV1.BLOCKED_ORIGINS.join(";")

function deps(overrides: Partial<Deps> = {}): Deps {
  return {
    platform: "linux",
    env: {},
    exists: (file) => file === BRAVE,
    which: (name) => (name === "npx" ? "/usr/bin/npx" : undefined),
    ...overrides,
  }
}

function resolved(info: ConfigBrowserV1.Info, overrides?: Partial<Deps>) {
  const result = ConfigBrowserV1.resolve(info, deps(overrides))
  if (!("server" in result)) throw new Error(`expected a server, got: ${result.problem}`)
  return result.server.command
}

describe("browser MCP server command", () => {
  test("pins the Playwright MCP version instead of latest", () => {
    expect(ConfigBrowserV1.PLAYWRIGHT_MCP_VERSION).toMatch(/^\d+\.\d+\.\d+$/)
    expect(resolved({ enabled: true })).toContain(`@playwright/mcp@${ConfigBrowserV1.PLAYWRIGHT_MCP_VERSION}`)
    expect(resolved({ enabled: true }).join(" ")).not.toContain("latest")
  })

  test("runs isolated, headless, with the found browser, no images and no page-supplied tools", () => {
    expect(resolved({ enabled: true })).toEqual([
      "npx",
      "-y",
      `@playwright/mcp@${ConfigBrowserV1.PLAYWRIGHT_MCP_VERSION}`,
      "--isolated",
      "--headless",
      "--executable-path",
      BRAVE,
      "--image-responses",
      "omit",
      "--output-dir",
      path.join(Global.Path.tmp, "browser"),
      "--no-webmcp",
      "--blocked-origins",
      BLOCKED,
    ])
  })

  test("leaves out --headless when headless is false", () => {
    expect(resolved({ enabled: true, headless: false })).not.toContain("--headless")
  })

  test("names the engine only for Chrome and Edge, which the server knows as channels", () => {
    const executable = { executable: BRAVE }
    expect(resolved({ enabled: true, engine: "chrome", ...executable })).toEqual(
      expect.arrayContaining(["--browser", "chrome"]),
    )
    expect(resolved({ enabled: true, engine: "brave", ...executable })).not.toContain("--browser")
  })

  test("drops the loopback and private-network block when allow_private is set", () => {
    const command = resolved({ enabled: true, allow_private: true })
    expect(command).not.toContain("--blocked-origins")
  })

  test("blocks loopback, private and link-local hosts by default", () => {
    for (const entry of ["localhost*", "127.*", "10.*", "192.168.*", "169.254.*", "[::1]*"]) {
      expect(ConfigBrowserV1.BLOCKED_ORIGINS).toContain(entry)
    }
    expect(ConfigBrowserV1.BLOCKED_ORIGINS).toContain("172.{16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31}.*")
  })

  test("uses browser.executable instead of searching when it exists", () => {
    const executable = "/opt/custom/brave"
    const command = resolved({ enabled: true, executable }, { exists: (file) => file === executable })
    expect(command).toEqual(expect.arrayContaining(["--executable-path", executable]))
  })

  test("reports a browser.executable that does not exist instead of searching", () => {
    const result = ConfigBrowserV1.resolve({ enabled: true, executable: "/nope/brave" }, deps())
    expect(result).toEqual({ problem: expect.stringContaining("/nope/brave") })
  })

  test("says what to do when Node is missing", () => {
    const result = ConfigBrowserV1.resolve({ enabled: true }, deps({ which: () => undefined }))
    expect(result).toEqual({ problem: expect.stringContaining("Node.js 20") })
  })

  test("says which browsers to install when none is found", () => {
    const result = ConfigBrowserV1.resolve({ enabled: true }, deps({ exists: () => false }))
    expect(result).toEqual({
      problem: expect.stringMatching(/Brave, Chrome, Chromium or Edge.*browser\.executable/),
    })
  })

  test("names the chosen engine when it is missing", () => {
    const result = ConfigBrowserV1.resolve({ enabled: true, engine: "msedge" }, deps())
    expect(result).toEqual({ problem: expect.stringContaining("Edge") })
  })

  test("accepts brave and the Chromium family, and rejects other engines", () => {
    expect(Schema.decodeUnknownSync(ConfigBrowserV1.Engine)("brave")).toBe("brave")
    expect(() => Schema.decodeUnknownSync(ConfigBrowserV1.Engine)("firefox")).toThrow()
  })
})
