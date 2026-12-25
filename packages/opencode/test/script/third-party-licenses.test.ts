import { describe, expect, test } from "bun:test"
import { isAllowedLicense, parseLicense } from "../../script/third-party-licenses"

describe("licence expressions", () => {
  test("a single allowed licence passes", () => {
    expect(isAllowedLicense("MIT")).toBe(true)
    expect(isAllowedLicense("Unicode-3.0")).toBe(true)
  })

  test("OR passes when one side is allowed", () => {
    expect(isAllowedLicense("MIT OR GPL-3.0-only")).toBe(true)
    expect(isAllowedLicense("(MIT OR Apache-2.0) AND Unicode-3.0")).toBe(true)
  })

  test("AND needs every side to be allowed", () => {
    expect(isAllowedLicense("MIT AND GPL-3.0-only")).toBe(false)
    expect(isAllowedLicense("GPL-3.0-only AND MIT")).toBe(false)
  })

  test("the old slash form means OR", () => {
    expect(isAllowedLicense("MIT/Apache-2.0")).toBe(true)
    expect(isAllowedLicense("GPL-3.0/AGPL-3.0")).toBe(false)
  })

  test("WITH is allowed only for a listed exception", () => {
    expect(isAllowedLicense("Apache-2.0 WITH LLVM-exception")).toBe(true)
    expect(isAllowedLicense("GPL-2.0-only WITH Classpath-exception-2.0")).toBe(false)
  })

  test("unknown and missing licences are not allowed", () => {
    expect(isAllowedLicense("UNKNOWN")).toBe(false)
    expect(isAllowedLicense("Proprietary")).toBe(false)
  })

  test("text that is not an expression is rejected, not allowed", () => {
    expect(() => parseLicense("")).toThrow("expected a licence")
    expect(() => parseLicense("MIT AND")).toThrow("expected a licence")
    expect(() => parseLicense("MIT MIT")).toThrow('extra "MIT"')
    expect(() => parseLicense("(MIT")).toThrow('expected )')
  })
})
