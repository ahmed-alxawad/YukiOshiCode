import { describe, expect, test } from "bun:test"
import type { Permission } from "@yukioshi/schema/permission"
import { McpParameters } from "@yukioshi/core/permission/mcp-parameters"
import { PermissionPolicy } from "@yukioshi/core/permission/policy"

const ACTION = "repo_github_write"
const mcp = { mcp: "github" }
const call = (input: Record<string, unknown>) => ({ ...mcp, input })

function check(rules: Permission.Ruleset, input: Record<string, unknown>, action = ACTION) {
  return McpParameters.effect(PermissionPolicy.fromRules(rules), action, call(input))
}

describe("McpParameters.parse", () => {
  test("splits a parameter name from its value pattern at the first colon", () => {
    expect(McpParameters.parse("repo:acme*")).toEqual({ name: "repo", pattern: "acme*" })
    expect(McpParameters.parse("repo:a:b")).toEqual({ name: "repo", pattern: "a:b" })
  })

  test("is not a parameter rule without a colon, without a name, or with a wildcard in the name", () => {
    expect(McpParameters.parse("*")).toBeUndefined()
    expect(McpParameters.parse("acme")).toBeUndefined()
    expect(McpParameters.parse(":acme")).toBeUndefined()
    expect(McpParameters.parse("*:acme")).toBeUndefined()
    expect(McpParameters.parse("re?o:acme")).toBeUndefined()
  })
})

describe("McpParameters.effect", () => {
  test("a deny on one parameter denies a call whose value matches", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: "acme/tools" })).toBe("deny")
  })

  test("an ask on one parameter asks for a call whose value matches", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "ask" }], { repo: "acme/tools" })).toBe("ask")
  })

  test("deny wins over ask when both match", () => {
    const rules: Permission.Ruleset = [
      { action: ACTION, resource: "repo:acme*", effect: "deny" },
      { action: ACTION, resource: "repo:*", effect: "ask" },
    ]
    expect(check(rules, { repo: "acme/tools" })).toBe("deny")
  })

  test("does nothing when no value matches", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: "other/x" })).toBeUndefined()
  })

  test("never applies an allow on a parameter", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "allow" }], { repo: "acme/x" })).toBeUndefined()
  })

  test("ignores whole-tool rules, which the normal evaluation already covers", () => {
    expect(check([{ action: ACTION, resource: "*", effect: "deny" }], { repo: "acme/x" })).toBeUndefined()
  })

  test("matches string, number and boolean parameters", () => {
    expect(check([{ action: ACTION, resource: "dry:true", effect: "ask" }], { dry: true })).toBe("ask")
    expect(check([{ action: ACTION, resource: "limit:5", effect: "deny" }], { limit: 5 })).toBe("deny")
    expect(check([{ action: ACTION, resource: "limit:5", effect: "deny" }], { limit: 50 })).toBeUndefined()
  })

  test("ignores parameters the call does not have", () => {
    const rules: Permission.Ruleset = [
      { action: ACTION, resource: "filter:*", effect: "deny" },
      { action: ACTION, resource: "tags:*", effect: "deny" },
      { action: ACTION, resource: "owner:*", effect: "deny" },
    ]
    expect(check(rules, { other: "x" })).toBeUndefined()
  })

  test("a value cannot forge another parameter's name", () => {
    const rules: Permission.Ruleset = [{ action: ACTION, resource: "repo:acme*", effect: "deny" }]
    expect(check(rules, { other: "repo:acme/x" })).toBeUndefined()
    expect(check(rules, { other: "x", repo: "other" })).toBeUndefined()
  })

  test("a * or : in a value is matched as an ordinary character", () => {
    const rules: Permission.Ruleset = [{ action: ACTION, resource: "repo:acme*", effect: "deny" }]
    expect(check(rules, { repo: "*" })).toBeUndefined()
    expect(check(rules, { repo: "acme:*" })).toBe("deny")
  })

  test("applies only to MCP calls and to the named action", () => {
    const rules: Permission.Ruleset = [{ action: ACTION, resource: "repo:acme*", effect: "deny" }]
    expect(McpParameters.effect(PermissionPolicy.fromRules(rules), ACTION, { input: { repo: "acme" } })).toBeUndefined()
    expect(check(rules, { repo: "acme" }, "other_tool")).toBeUndefined()
  })

  test("reads rules from every layer of a policy", () => {
    const policy = PermissionPolicy.override(
      PermissionPolicy.fromRules([{ action: ACTION, resource: "*", effect: "allow" }]),
      [{ action: ACTION, resource: "repo:acme*", effect: "ask" }],
    )
    expect(McpParameters.effect(policy, ACTION, call({ repo: "acme/x" }))).toBe("ask")
  })
})

describe("McpParameters.effect cannot be dodged by how the value is written", () => {
  test("matches a value whatever its letter case, as GitHub-style owners are not case-sensitive", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: "ACME/tools" })).toBe("deny")
  })

  test("matches a value passed as a list when one item matches", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: ["other/x", "acme/y"] })).toBe(
      "deny",
    )
  })

  test("a deny on any value still covers an object or a null value", () => {
    expect(check([{ action: ACTION, resource: "repo:*", effect: "deny" }], { repo: { name: "acme" } })).toBe("deny")
    expect(check([{ action: ACTION, resource: "repo:*", effect: "deny" }], { repo: null })).toBe("deny")
  })

  test("matches a value with surrounding spaces as its trimmed text", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: " acme/x " })).toBe("deny")
  })
})

describe("McpParameters.effect with a parameter name in another letter case", () => {
  test("a deny applies to the parameter written as Repo", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { Repo: "acme/x" })).toBe("deny")
  })

  test("a deny applies when one of two spellings of the parameter matches", () => {
    expect(check([{ action: ACTION, resource: "repo:acme*", effect: "deny" }], { repo: "other", REPO: "acme/x" })).toBe(
      "deny",
    )
  })
})
