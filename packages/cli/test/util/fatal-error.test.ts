import { describe, expect, test } from "bun:test"
import { Cause } from "effect"
import { debugRequested, formatFatalError } from "../../src/util/fatal-error"
import { serveStartError } from "../../src/util/serve-error"

describe("fatal error text", () => {
  test("shows the sentence a command failed with, without a stack", () => {
    expect(formatFatalError(Cause.fail(new Error("Session not found: ses_1")))).toBe("Session not found: ses_1")
  })

  test("says that an unexpected error is one and how to see more", () => {
    const text = formatFatalError(Cause.die(new TypeError("x is not a function")))
    expect(text).toContain("no specific advice for")
    expect(text).toContain("x is not a function")
    expect(text).toContain("--log-level debug")
    expect(text).not.toContain("    at ")
  })

  test("masks a key in the message and keeps the stack for debugging", () => {
    const key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"
    expect(formatFatalError(Cause.fail(new Error(`bad key ${key}`)))).not.toContain(key)
    expect(formatFatalError(Cause.fail(new Error("boom")), true)).toContain("    at ")
    expect(debugRequested(["run", "--log-level", "DEBUG"])).toBe(true)
    expect(debugRequested(["run", "--log-level=debug"])).toBe(true)
    expect(debugRequested(["run", "--log-level", "info"])).toBe(false)
    expect(debugRequested(["run", "debug"])).toBe(false)
  })

  test("names the fix when the server cannot listen", () => {
    const inUse = new Error("listen failed", { cause: Object.assign(new Error("x"), { code: "EADDRINUSE" }) })
    expect((serveStartError(inUse, "127.0.0.1", 4096) as Error).message).toContain("Port 4096 on 127.0.0.1 is already in use")
    const other = new Error("database is locked")
    expect(serveStartError(other, "127.0.0.1", 4096)).toBe(other)
  })
})
