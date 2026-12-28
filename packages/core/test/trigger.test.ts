import { describe, expect, test } from "bun:test"
import {
  bearerToken,
  constantTimeCompare,
  isAllowedDirectory,
  isPlainDirectory,
  resolveTriggers,
  settings,
  sessionRules,
} from "../src/trigger"
import * as Policy from "../src/permission/policy"

const token = "t".repeat(32)

describe("resolveTriggers", () => {
  test("is off unless enabled", () => {
    expect(resolveTriggers(undefined, { TOKEN: token })).toEqual({ enabled: false })
    expect(resolveTriggers({ token_env: "TOKEN" }, { TOKEN: token })).toEqual({ enabled: false })
  })

  test("refuses when the token variable is not named", () => {
    const result = resolveTriggers({ enabled: true }, { TOKEN: token })
    expect(result).toMatchObject({ enabled: false })
    expect(result.enabled === false && result.reason).toContain("'token_env' is not set")
  })

  test("refuses when the named variable is unset or blank", () => {
    expect(resolveTriggers({ enabled: true, token_env: "TOKEN" }, {})).toMatchObject({ enabled: false })
    expect(resolveTriggers({ enabled: true, token_env: "TOKEN" }, { TOKEN: "   " })).toMatchObject({ enabled: false })
  })

  test("refuses a token shorter than 32 characters", () => {
    const result = resolveTriggers({ enabled: true, token_env: "TOKEN" }, { TOKEN: "short" })
    expect(result.enabled === false && result.reason).toContain("shorter than 32 characters")
  })

  test("enables with the token, the directory list, and review as the default mode", () => {
    expect(
      resolveTriggers({ enabled: true, token_env: "TOKEN", directories: ["/work/a"] }, { TOKEN: token }),
    ).toEqual({ enabled: true, token, directories: ["/work/a"], mode: "review" })
  })

  test("uses plan mode only when asked for it", () => {
    const result = resolveTriggers({ enabled: true, token_env: "TOKEN", mode: "plan" }, { TOKEN: token })
    expect(result).toMatchObject({ enabled: true, mode: "plan" })
  })
})

describe("constantTimeCompare", () => {
  test("accepts only the same string", () => {
    expect(constantTimeCompare(token, token)).toBe(true)
    expect(constantTimeCompare(token, `${token}x`)).toBe(false)
    expect(constantTimeCompare("", token)).toBe(false)
  })
})

describe("bearerToken", () => {
  test("reads a bearer token and refuses other schemes or empty values", () => {
    expect(bearerToken(`Bearer ${token}`)).toBe(token)
    expect(bearerToken(`Basic ${token}`)).toBeUndefined()
    expect(bearerToken("Bearer ")).toBeUndefined()
    expect(bearerToken(undefined)).toBeUndefined()
  })
})

describe("directory rules", () => {
  test("refuses a request directory that contains ..", () => {
    expect(isPlainDirectory("/work/../etc")).toBe(false)
    expect(isPlainDirectory("   ")).toBe(false)
    expect(isPlainDirectory("/work/app")).toBe(true)
  })

  test("allows only a directory that is in the resolved list", () => {
    expect(isAllowedDirectory("/real/work/app", ["/real/work/app"])).toBe(true)
    expect(isAllowedDirectory("/real/work/app/sub", ["/real/work/app"])).toBe(false)
    expect(isAllowedDirectory("/real/work/app", [])).toBe(false)
  })
})

describe("settings", () => {
  const doc = (path: string, triggers?: { enabled?: boolean; token_env?: string; mode?: "review" | "plan" }) =>
    ({ type: "document", path, info: { triggers } }) as never

  test("reads only the global config folder, so a project file cannot enable triggers", () => {
    const entries = [doc("/home/u/proj/.yukioshi/config.json", { enabled: true, token_env: "TOKEN" })]
    expect(settings(entries, "/home/u/.config/yukioshi")).toBeUndefined()
  })

  test("takes the last global document that sets triggers", () => {
    const entries = [
      doc("/home/u/.config/yukioshi/a.json", { enabled: false }),
      doc("/home/u/.config/yukioshi/b.json", { enabled: true, token_env: "TOKEN", mode: "plan" }),
      doc("/home/u/proj/.yukioshi/config.json", { enabled: false }),
    ]
    expect(settings(entries, "/home/u/.config/yukioshi")).toEqual({ enabled: true, token_env: "TOKEN", mode: "plan" })
  })
})

describe("sessionRules", () => {
  const agent = [{ action: "*", resource: "*", effect: "allow" }] as const
  test("review asks for everything but reads, and keeps the agent's scoped asks", () => {
    const policy = Policy.fromRules(
      [...agent, { action: "read", resource: "*.env", effect: "ask" }],
      sessionRules("review", [...agent, { action: "read", resource: "*.env", effect: "ask" }]),
    )
    expect(Policy.evaluate(policy, "bash", "ls").effect).toBe("ask")
    expect(Policy.evaluate(policy, "edit", "src/a.ts").effect).toBe("ask")
    expect(Policy.evaluate(policy, "read", "src/a.ts").effect).toBe("allow")
    expect(Policy.evaluate(policy, "read", "config/.env").effect).toBe("ask")
  })
  test("plan denies everything but reads", () => {
    const rules = sessionRules("plan", [...agent])
    const policy = Policy.fromRules(rules)
    expect(Policy.evaluate(policy, "edit", "a.ts").effect).toBe("deny")
    expect(Policy.evaluate(policy, "grep", "a.ts").effect).toBe("allow")
  })
  test("an agent that asks to read gets no read grant", () => {
    const rules = sessionRules("review", [{ action: "read", resource: "*", effect: "ask" }])
    expect(Policy.evaluate(Policy.fromRules([{ action: "read", resource: "*", effect: "ask" }], rules), "read", "a").effect).toBe("ask")
  })
})
