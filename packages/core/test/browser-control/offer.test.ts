import { describe, expect, test } from "bun:test"
import { offered } from "@yukioshi/core/tool/plugin/browser-control"

// The browser tools are offered only when browser_control is on in the user's file, the Playwright browser setting is
// off, and the program exists. Otherwise no browser tool is offered.
const user = (info: object) => ({ type: "document", path: "/home/user/.config/yukioshi/yukioshi.json", info }) as never
const program = (folder: string) => ({ YUKIOSHI_BROWSER: `${folder}/yukioshi-browser` }) as NodeJS.ProcessEnv

describe("browser tools offer", () => {
  test("off by default: no program, no problem, nothing offered", () => {
    expect(offered([], "/work/app", program("/nonexistent"))).toEqual({})
  })

  test("the Playwright browser setting on: not offered, with a warning", () => {
    const entries = [user({ browser_control: { enabled: true }, browser: { enabled: true } })]
    const result = offered(entries, "/work/app", program("/nonexistent"))
    expect(result.program).toBeUndefined()
    expect(result.problem).toContain("Playwright browser setting is on")
  })

  test("turned on with no program found: not offered, with a warning", () => {
    const entries = [user({ browser_control: { enabled: true } })]
    const result = offered(entries, "/work/app", program("/nonexistent"))
    expect(result.program).toBeUndefined()
    expect(result.problem).toContain("was not found")
  })

  // Finding 5: the Playwright setting merges across documents, as its own plugin reads it: a later partial document
  // does not turn an earlier `enabled: true` off.
  test("the Playwright setting on in an earlier document is found when a later one only sets other keys", () => {
    const entries = [
      user({ browser_control: { enabled: true }, browser: { enabled: true } }),
      user({ browser: { headless: false } }),
    ]
    const result = offered(entries, "/work/app", program("/nonexistent"))
    expect(result.program).toBeUndefined()
    expect(result.problem).toContain("Playwright browser setting is on")
  })
})
