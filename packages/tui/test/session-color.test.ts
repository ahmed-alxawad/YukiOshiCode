import { describe, expect, test } from "bun:test"
import { parseSessionColor, sessionColor, setSessionColor } from "../src/util/session-color"

describe("session prompt colour", () => {
  test("accepts theme colour names and off, rejects anything else", () => {
    expect(parseSessionColor(" Accent ")).toBe("accent")
    expect(parseSessionColor("off")).toBe("off")
    expect(parseSessionColor("reset")).toBe("off")
    expect(parseSessionColor("purple-ish")).toBeUndefined()
    expect(parseSessionColor("")).toBeUndefined()
  })

  test("each session has its own colour, off removes it", () => {
    expect(sessionColor("ses_a")).toBeUndefined()
    setSessionColor("ses_a", "accent")
    setSessionColor("ses_b", "interactive")
    expect(sessionColor("ses_a")).toBe("accent")
    expect(sessionColor("ses_b")).toBe("interactive")
    setSessionColor("ses_a", "off")
    expect(sessionColor("ses_a")).toBeUndefined()
    expect(sessionColor("ses_b")).toBe("interactive")
    expect(sessionColor(undefined)).toBeUndefined()
  })
})
