import { expect, test } from "bun:test"
import { selectTheme, selectThemeMode, supportsThemeMode, themeModes } from "@yukioshi/theme/tui"
import { getOriginalClassicTheme } from "../../../src/theme"

test("selects complete light and dark themes independently", () => {
  const light = selectTheme(getOriginalClassicTheme(), "light")
  const dark = selectTheme(getOriginalClassicTheme(), "dark")
  expect(selectTheme(getOriginalClassicTheme())).toEqual(light)
  expect(light.hue).toEqual(getOriginalClassicTheme().light.hue)
  expect(dark.text).toEqual(getOriginalClassicTheme().base.text)
  expect(dark.hue).toEqual(getOriginalClassicTheme().dark.hue)
  expect(selectThemeMode(getOriginalClassicTheme(), "dark")).toEqual({ theme: dark, mode: "dark" })
})

test("selects the available mode when the requested mode is missing", () => {
  const lightOnly = { base: getOriginalClassicTheme().base, light: getOriginalClassicTheme().light } as const
  const darkOnly = { base: getOriginalClassicTheme().base, dark: getOriginalClassicTheme().dark } as const

  expect(themeModes(lightOnly)).toEqual(["light"])
  expect(themeModes(darkOnly)).toEqual(["dark"])
  expect(supportsThemeMode(lightOnly, "light")).toBeTrue()
  expect(supportsThemeMode(lightOnly, "dark")).toBeFalse()
  expect(selectThemeMode(lightOnly, "dark")).toEqual({ theme: selectTheme(getOriginalClassicTheme(), "light"), mode: "light" })
  expect(selectThemeMode(darkOnly, "light")).toEqual({ theme: selectTheme(getOriginalClassicTheme(), "dark"), mode: "dark" })
})
