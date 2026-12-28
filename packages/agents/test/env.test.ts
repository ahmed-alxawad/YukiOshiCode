import { describe, expect, test } from "bun:test"
import { backendEnvironment } from "../src/env"

describe("backendEnvironment", () => {
  test("removes YukiOshi's provider keys and keeps the rest", () => {
    const result = backendEnvironment({
      PATH: "/usr/bin",
      ANTHROPIC_API_KEY: "secret",
      OPENAI_API_KEY: "secret",
      HOME: "/home/user",
    })
    expect(result).toEqual({ PATH: "/usr/bin", HOME: "/home/user" })
  })

  test("matches key names without regard to case", () => {
    expect(backendEnvironment({ Groq_Api_Key: "secret" })).toEqual({})
  })

  test("drops YukiOshi's own passwords and sign-ins, as the shared child environment does", () => {
    const result = backendEnvironment({ PATH: "/usr/bin", YUKIOSHI_PASSWORD: "secret", YUKIOSHI_API_KEY: "secret" })
    expect(result).toEqual({ PATH: "/usr/bin" })
  })
})
