import { describe, expect, test } from "bun:test"
import { logoHidden } from "../src/util/hide-logo"

describe("hide logo", () => {
  test("the logo is shown when the variable is not set", () => {
    expect(logoHidden({})).toBe(false)
    expect(logoHidden({ YUKIOSHI_HIDE_LOGO: "" })).toBe(false)
    expect(logoHidden({ YUKIOSHI_HIDE_LOGO: "0" })).toBe(false)
  })

  test("1, true and on hide the logo", () => {
    expect(logoHidden({ YUKIOSHI_HIDE_LOGO: "1" })).toBe(true)
    expect(logoHidden({ YUKIOSHI_HIDE_LOGO: " TRUE " })).toBe(true)
    expect(logoHidden({ YUKIOSHI_HIDE_LOGO: "on" })).toBe(true)
  })
})
