import { expect, test } from "bun:test"
import { TuiKeybind } from "../../src/config/keybind"
import { builtins } from "../../src/plugin/builtins"
import { TERMINAL_SETUP_MESSAGE } from "../../src/feature-plugins/session/terminal-setup"

test("/terminal-setup names fallback keys that really insert a new line", () => {
  const bindings = JSON.stringify(TuiKeybind.Definitions["input.newline"].default)
  expect(bindings).toContain("ctrl+j")
  expect(bindings).toContain("alt+return")
  expect(TERMINAL_SETUP_MESSAGE).toContain("Ctrl+J")
  expect(TERMINAL_SETUP_MESSAGE).toContain("Alt+Enter")
})

test("/terminal-setup is a builtin plugin", () => {
  expect(builtins.some((plugin) => plugin.id === "yukioshi.terminal-setup")).toBe(true)
})
