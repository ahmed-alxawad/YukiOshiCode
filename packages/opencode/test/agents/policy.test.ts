import { describe, expect, test } from "bun:test"
import { policyFor, type RuleInput } from "../../src/agents/policy"

const rule = (permission: string, pattern: string, action: RuleInput["action"]): RuleInput => ({
  permission,
  pattern,
  action,
})

const find = (rules: { action: string; pattern: string; effect: string }[], action: string, pattern: string) =>
  rules.find((item) => item.action === action && item.pattern === pattern)?.effect

describe("agents job policy", () => {
  test("a broad command allow is asked, not allowed, because the backend would widen it", () => {
    const policy = policyFor([rule("bash", "*", "allow")], "manual")
    expect(find(policy.rules!, "command", "*")).toBe("ask")
  })

  test("an exact command allow stays an allow", () => {
    const policy = policyFor([rule("bash", "git status", "allow")], "manual")
    expect(find(policy.rules!, "command", "git status")).toBe("allow")
  })

  test("a later deny keeps precedence over an earlier allow", () => {
    const policy = policyFor([rule("bash", "*", "allow"), rule("bash", "rm -rf *", "deny")], "manual")
    const order = policy.rules!.filter((item) => item.action === "command")
    expect(order.map((item) => item.pattern)).toEqual(["rm -rf *", "*"])
    expect(order[0].effect).toBe("deny")
  })

  test("a pattern the backend reads differently is asked, even when it is a deny", () => {
    const policy = policyFor([rule("bash", "rm ?", "deny")], "manual")
    expect(find(policy.rules!, "command", "rm ?")).toBe("ask")
  })

  test("a wildcard permission key covers every action", () => {
    const policy = policyFor([rule("*", "*", "deny")], "manual")
    for (const action of ["command", "edit", "read", "network", "tool"]) {
      expect(find(policy.rules!, action, "*")).toBe("deny")
    }
  })

  test("tool allows are asked, since the backend does not know YukiOshi's tools", () => {
    const policy = policyFor([rule("external_directory", "*", "allow")], "manual")
    expect(find(policy.rules!, "tool", "*")).toBe("ask")
  })

  test("plan mode is read-only and refuses everything but reads", () => {
    const policy = policyFor([rule("*", "*", "allow")], "plan")
    expect(policy.access).toBe("read_only")
    expect(policy.network).toBe(false)
    expect(find(policy.rules!, "edit", "*")).toBe("deny")
    expect(find(policy.rules!, "command", "*")).toBe("deny")
    expect(find(policy.rules!, "read", "*")).toBe("allow")
  })

  test("review mode asks for everything the rules would allow", () => {
    const policy = policyFor([rule("*", "*", "allow")], "review")
    expect(policy.network).toBe(false)
    expect(find(policy.rules!, "edit", "*")).toBe("ask")
    expect(find(policy.rules!, "read", "*")).toBe("ask")
  })

  test("edits denied for the whole project give read-only access", () => {
    expect(policyFor([rule("edit", "*", "deny")], "manual").access).toBe("read_only")
    expect(policyFor([rule("*", "*", "allow")], "manual").access).toBe("project")
  })

  test("the network is open only when web fetching is allowed for every address", () => {
    expect(policyFor([rule("webfetch", "*", "allow")], "manual").network).toBe(true)
    expect(policyFor([rule("webfetch", "*", "ask")], "manual").network).toBe(false)
  })

  test("a job may never start other jobs", () => {
    const policy = policyFor([rule("*", "*", "allow")], "auto-all")
    expect(policy.rules!.at(-1)).toEqual({ action: "tool", pattern: "agents", effect: "deny" })
  })

  test("the policy never has full access", () => {
    for (const mode of ["manual", "auto", "auto-all", "plan", "review"] as const) {
      expect(policyFor([rule("*", "*", "allow")], mode).access).not.toBe("full")
    }
  })
})
