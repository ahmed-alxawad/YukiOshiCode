import { describe, expect, test } from "bun:test"
import { Duration } from "effect"
import { envTimeout } from "../../src/process.js"

describe("envTimeout", () => {
  const name = "YUKIOSHI_TEST_ENV_TIMEOUT_MS"

  test("falls back when the variable is unset", () => {
    delete process.env[name]
    expect(Duration.toMillis(envTimeout(name, 120_000))).toBe(120_000)
  })

  test("reads a positive number of milliseconds on every call", () => {
    process.env[name] = "2500"
    expect(Duration.toMillis(envTimeout(name, 120_000))).toBe(2500)
    process.env[name] = "0"
    expect(Duration.toMillis(envTimeout(name, 120_000))).toBe(120_000)
    process.env[name] = "soon"
    expect(Duration.toMillis(envTimeout(name, 120_000))).toBe(120_000)
    delete process.env[name]
  })
})
