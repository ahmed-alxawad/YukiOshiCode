import { expect, test } from "bun:test"
import { clientPermissionMode, nextPermissionMode } from "../src/context/session-permission-mode"

test("cycles manual, auto, auto-all and plan; review leads back to manual", () => {
  expect((["manual", "auto", "auto-all", "plan", "review"] as const).map(nextPermissionMode)).toEqual([
    "auto",
    "auto-all",
    "plan",
    "manual",
    "manual",
  ])
})

test("a chosen mode decides whether requests are answered here", () => {
  expect(clientPermissionMode(undefined, "autoaccept")).toBe("autoaccept")
  expect(clientPermissionMode("auto-all", "prompt")).toBe("autoaccept")
  for (const mode of ["manual", "auto", "plan", "review"] as const)
    expect(clientPermissionMode(mode, "autoaccept")).toBe("prompt")
})
