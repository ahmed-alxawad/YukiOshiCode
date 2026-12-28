import { expect, test } from "bun:test"
import { statusTerminalTitle, statusTitle, toggleStatusTitle } from "../../src/ui/terminal-title"

test("the status title starts off and toggles", () => {
  expect(statusTitle()).toBe(false)
  expect(toggleStatusTitle()).toBe(true)
  expect(toggleStatusTitle()).toBe(false)
})

test("the status title shows working or ready and the session name", () => {
  expect(statusTerminalTitle({ title: "Fix login", running: true })).toBe("YukiOshi · working · Fix login")
  expect(statusTerminalTitle({ title: "Fix login", running: false })).toBe("YukiOshi · ready · Fix login")
  expect(statusTerminalTitle({ running: false })).toBe("YukiOshi · ready")
  const long = statusTerminalTitle({ title: "x".repeat(80), running: true })
  expect(long).toBe(`YukiOshi · working · ${"x".repeat(37)}…`)
})
