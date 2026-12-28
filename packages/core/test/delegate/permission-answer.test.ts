import { describe, expect, test } from "bun:test"
import { permissionAnswer } from "../../src/tool/plugin/delegate"

const options = [
  { optionId: "always", name: "Always", kind: "allow_always" },
  { optionId: "once", name: "Once", kind: "allow_once" },
  { optionId: "no", name: "No", kind: "reject_once" },
] as const

describe("delegate permission answers", () => {
  test("an allowed action picks the one-time allow option, never the always option", () => {
    expect(permissionAnswer(options, true)).toEqual({ outcome: "selected", optionId: "once" })
  })

  test("a refused action picks the reject option", () => {
    expect(permissionAnswer(options, false)).toEqual({ outcome: "selected", optionId: "no" })
  })

  test("with no matching option the request is cancelled, never allowed", () => {
    const alwaysOnly = [{ optionId: "always", name: "Always", kind: "allow_always" }] as const
    expect(permissionAnswer(alwaysOnly, true)).toEqual({ outcome: "cancelled" })
    expect(permissionAnswer(alwaysOnly, false)).toEqual({ outcome: "cancelled" })
  })
})
