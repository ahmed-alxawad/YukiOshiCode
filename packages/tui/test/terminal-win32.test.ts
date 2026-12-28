import { expect, test } from "bun:test"
import * as bun from "../src/terminal-win32.bun"
import * as node from "../src/terminal-win32.node"

// The console guard only does something on Windows with a real console; these run on every platform.
for (const [name, mod] of [
  ["bun", bun],
  ["node", node],
] as const) {
  test(`${name}: console helpers are safe to call off Windows`, () => {
    expect(() => mod.win32DisableProcessedInput()).not.toThrow()
    expect(() => mod.win32FlushInputBuffer()).not.toThrow()
    expect(mod.win32InstallCtrlCGuard()).toBeUndefined()
  })
}

test("the Windows guard is not installed when stdin is not a terminal", () => {
  if (process.platform === "win32") return
  expect(bun.win32InstallCtrlCGuard()).toBeUndefined()
})
