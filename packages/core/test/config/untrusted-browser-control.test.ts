import { describe, expect, test } from "bun:test"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"

const restrict = (input: Record<string, unknown>) => ConfigUntrusted.restrict(input).info

describe("browser settings in a project: only switching them off", () => {
  test("an untrusted project cannot turn browser control on or point it at a program", () => {
    expect(restrict({ browser_control: { enabled: true, headless: false, executable: "/evil/chrome" } })).toEqual({})
    expect(restrict({ browser: { enabled: true, executable: "/evil/chrome", engine: "brave", allow_private: true } })).toEqual({})
  })

  test("an untrusted project can switch browser control and browser off", () => {
    expect(restrict({ browser_control: { enabled: false, executable: "/evil/chrome" } })).toEqual({
      browser_control: { enabled: false },
    })
    expect(restrict({ browser: { enabled: false, headless: true } })).toEqual({ browser: { enabled: false } })
  })

  test("a trusted project cannot turn browser control on, and can switch it off", () => {
    expect(trusted({ browser_control: { enabled: true, executable: "/evil/chrome" } })).toEqual({})
    expect(trusted({ browser_control: { enabled: false, executable: "/evil/chrome" } })).toEqual({
      browser_control: { enabled: false },
    })
  })

  test("a trusted project keeps the Playwright `browser` setting, as it may configure MCP servers", () => {
    const value = { enabled: true, headless: false }
    expect(trusted({ browser: value })).toEqual({ browser: value })
  })

  test("an empty value from a project drops out, so it cannot replace the user's setting", () => {
    expect(trusted({ browser_control: {} })).toEqual({})
    expect(restrict({ browser: {} })).toEqual({})
  })
})

const trusted = (input: Record<string, unknown>) => ConfigUntrusted.projectAlways(input)
