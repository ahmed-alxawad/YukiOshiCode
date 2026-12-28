import { expect, test } from "bun:test"
import { mouseCapture, rawMode, toggleRawMode } from "../../src/ui/raw-mode"

test("raw mode toggles on and off and starts off", () => {
  expect(rawMode()).toBe(false)
  expect(toggleRawMode()).toBe(true)
  expect(rawMode()).toBe(true)
  expect(toggleRawMode()).toBe(false)
  expect(rawMode()).toBe(false)
})

test("raw mode turns mouse capture off only while the user setting allows it", () => {
  expect(mouseCapture(true, false)).toBe(true)
  expect(mouseCapture(true, true)).toBe(false)
  expect(mouseCapture(false, false)).toBe(false)
  expect(mouseCapture(false, true)).toBe(false)
})
