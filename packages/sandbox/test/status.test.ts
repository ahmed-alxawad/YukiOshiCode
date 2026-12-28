import { describe, expect, test } from "bun:test"
import { status } from "../src/backend"

describe("sandbox status per platform", () => {
  test("an unknown platform is reported unavailable", () => {
    const result = status("freebsd")
    expect(result.available).toBe(false)
    expect(result.summary).toContain("No sandbox backend")
  })

  test("a linux without bubblewrap names the install command", () => {
    const missing = { support: () => ({ available: false, reason: "No usable Bubblewrap executable is available" }), prepare: () => { throw new Error("unused") } }
    const result = status("linux", missing as never)
    expect(result.available).toBe(false)
    expect(result.summary).toContain("bubblewrap missing or unusable")
    expect(result.summary).toContain("apt install bubblewrap")
  })

  test("a working linux backend is reported available", () => {
    const ok = { support: () => ({ available: true }), prepare: () => { throw new Error("unused") } }
    expect(status("linux", ok as never)).toMatchObject({ available: true })
    expect(status("darwin", ok as never)).toMatchObject({ available: true })
  })
})
