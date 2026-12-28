import { describe, expect, test } from "bun:test"
import { policyFor as policyForLevel, type RuleInput } from "../../src/background-agents/policy"
import type { Network } from "@yukioshi/agents"

// The network is the level the job is given; most tests do not care, so they get the default.
const policyFor = (rules: RuleInput[], mode: Parameters<typeof policyForLevel>[1], network: Network = "service") =>
  policyForLevel(rules, mode, network)

const rule = (permission: string, pattern: string, action: RuleInput["action"]): RuleInput => ({
  permission,
  pattern,
  action,
})

const find = (rules: { action: string; pattern: string; effect: string }[], action: string, pattern: string) =>
  rules.find((item) => item.action === action && item.pattern === pattern)?.effect

// The default rules of the build agent (packages/opencode/src/agent/agent.ts), as YukiOshi stores them.
const BUILD_DEFAULTS: RuleInput[] = [
  rule("*", "*", "allow"),
  rule("doom_loop", "*", "ask"),
  rule("external_directory", "*", "ask"),
  rule("external_directory", "/home/me/.local/share/yukioshi/tmp/*", "allow"),
  rule("question", "*", "deny"),
  rule("plan_enter", "*", "deny"),
  rule("plan_exit", "*", "deny"),
  rule("read", "*", "allow"),
  rule("read", "*.env", "ask"),
  rule("read", "*.env.*", "ask"),
  rule("read", "*.env.example", "allow"),
  rule("agents", "*", "ask"),
]

describe("agents job policy", () => {
  test("a broad command allow is asked, not allowed, because the backend would widen it", () => {
    const policy = policyFor([rule("bash", "*", "allow")], "manual")
    expect(find(policy.rules!, "command", "*")).toBe("ask")
  })

  test("an exact command allow stays an allow", () => {
    const policy = policyFor([rule("bash", "git status", "allow")], "manual")
    expect(find(policy.rules!, "command", "git status")).toBe("allow")
  })

  test("a later deny is written before an earlier allow", () => {
    const policy = policyFor([rule("bash", "*", "allow"), rule("bash", "rm -rf *", "deny")], "manual")
    const order = policy.rules!.filter((item) => item.action === "command")
    expect(order[0]).toEqual({ action: "command", pattern: "rm -rf *", effect: "deny" })
    expect(order.at(-1)).toEqual({ action: "command", pattern: "*", effect: "ask" })
  })

  test("a deny on the bare command also covers the command without arguments", () => {
    const policy = policyFor([rule("bash", "ls *", "deny")], "manual")
    expect(find(policy.rules!, "command", "ls *")).toBe("deny")
    expect(find(policy.rules!, "command", "ls")).toBe("deny")
  })

  test("an ask on the bare command also covers the command without arguments", () => {
    const policy = policyFor([rule("bash", "git *", "ask")], "manual")
    expect(find(policy.rules!, "command", "git *")).toBe("ask")
    expect(find(policy.rules!, "command", "git")).toBe("ask")
  })

  test("a broad command allow asks for the bare command too, never allows it", () => {
    const policy = policyFor([rule("bash", "git *", "allow")], "manual")
    expect(find(policy.rules!, "command", "git")).toBe("ask")
  })

  test("a ? in a deny widens to what it meant, so that the backend still denies it", () => {
    const policy = policyFor([rule("bash", "rm ?", "deny")], "manual")
    expect(find(policy.rules!, "command", "rm *")).toBe("deny")
  })

  test("a ? in an allow cannot be read the same way, so it asks", () => {
    const policy = policyFor([rule("edit", "*", "allow"), rule("edit", "src/?.ts", "allow")], "manual")
    expect(find(policy.rules!, "edit", "src/*.ts")).toBe("ask")
  })

  test("a deny with ? is written before the broader allow beneath it", () => {
    const policy = policyFor([rule("edit", "*", "allow"), rule("edit", "src/?.ts", "deny")], "manual")
    const edits = policy.rules!.filter((item) => item.action === "edit")
    expect(edits[0]).toEqual({ action: "edit", pattern: "src/*.ts", effect: "deny" })
  })

  test("a wildcard permission key covers every action", () => {
    const policy = policyFor([rule("*", "*", "deny")], "manual")
    for (const action of ["command", "edit", "read", "network", "tool"]) {
      expect(find(policy.rules!, action, "*")).toBe("deny")
    }
  })

  test("a partial wildcard key covers only the names it matches", () => {
    const policy = policyFor([rule("playwright_*", "*", "allow")], "manual")
    expect(policy.rules!.filter((item) => item.action !== "tool")).toEqual([])
    expect(find(policy.rules!, "tool", "playwright_*")).toBe("ask")
  })

  test("an alias allow never widens its action, but its deny still counts", () => {
    const policy = policyFor([rule("websearch", "*", "allow"), rule("webfetch", "*", "deny")], "manual")
    const network = policy.rules!.filter((item) => item.action === "network")
    expect(network[0]).toEqual({ action: "network", pattern: "*", effect: "deny" })
    expect(network.some((item) => item.effect === "allow")).toBe(false)
  })

  test("a rule about a tool that is not one of the actions names that tool and asks", () => {
    const policy = policyFor([rule("question", "*", "deny")], "manual")
    expect(find(policy.rules!, "tool", "question")).toBe("deny")
    expect(policy.rules!.some((item) => item.action === "tool" && item.pattern === "*")).toBe(false)
  })

  test("tool allows are asked, since the backend does not know YukiOshi's tools", () => {
    const policy = policyFor([rule("external_directory", "*", "allow")], "manual")
    expect(find(policy.rules!, "tool", "external_directory")).toBe("ask")
  })

  test("the default rules of build keep the .env asks in front of the general read allow", () => {
    const policy = policyFor(BUILD_DEFAULTS, "manual")
    const reads = policy.rules!.filter((item) => item.action === "read")
    expect(reads.slice(0, 3)).toEqual([
      { action: "read", pattern: "*.env.example", effect: "allow" },
      { action: "read", pattern: "*.env.*", effect: "ask" },
      { action: "read", pattern: "*.env", effect: "ask" },
    ])
    expect(policy.access).toBe("project")
    expect(policy.network).toBe("service")
  })

  test("plan mode is read-only and refuses everything but reads", () => {
    const policy = policyFor([rule("*", "*", "allow")], "plan")
    expect(policy.access).toBe("read_only")
    expect(policy.network).toBe("off")
    expect(find(policy.rules!, "edit", "*")).toBe("deny")
    expect(find(policy.rules!, "command", "*")).toBe("deny")
    expect(find(policy.rules!, "read", "*")).toBe("allow")
  })

  test("review mode asks for everything the rules would allow", () => {
    const policy = policyFor([rule("*", "*", "allow")], "review", "full")
    expect(policy.network).toBe("off")
    expect(find(policy.rules!, "edit", "*")).toBe("ask")
    expect(find(policy.rules!, "read", "*")).toBe("ask")
  })

  test("edits denied for the whole project give read-only access", () => {
    expect(policyFor([rule("edit", "*", "deny")], "manual").access).toBe("read_only")
    expect(policyFor([rule("*", "*", "allow")], "manual").access).toBe("project")
  })

  test("the network is the level the job is given, and web rules do not change it", () => {
    expect(policyFor([rule("webfetch", "*", "allow")], "manual", "service").network).toBe("service")
    expect(policyFor([rule("webfetch", "*", "allow")], "manual", "off").network).toBe("off")
    expect(policyFor([rule("webfetch", "*", "allow")], "manual", "full").network).toBe("full")
  })

  test("plan mode gets no network, whatever level it is given", () => {
    expect(policyFor([rule("*", "*", "allow")], "plan", "full").network).toBe("off")
  })

  test("a job may never start other jobs, and that rule comes first", () => {
    const policy = policyFor([rule("*", "*", "allow")], "auto-all")
    expect(policy.rules![0]).toEqual({ action: "tool", pattern: "agents", effect: "deny" })
  })

  test("the policy never has full access", () => {
    for (const mode of ["manual", "auto", "auto-all", "plan", "review"] as const) {
      expect(policyFor([rule("*", "*", "allow")], mode).access).not.toBe("full")
    }
  })
})
