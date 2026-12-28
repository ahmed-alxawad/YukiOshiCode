import { describe, expect, test } from "bun:test"
import { Agent } from "@yukioshi/core/agent"
import { Permission } from "@yukioshi/core/permission"
import { ConfigBrowserControl } from "@yukioshi/schema/config/browser-control"
import { Permission as PermissionSchema } from "@yukioshi/schema/permission"

// The default ruleset of every agent (and of plan mode) for the Rust browser's action "browser_control". A question for each
// effect, reading allowed, and nothing in a default may turn a question into no question.
const agent = Agent.Info.default(Agent.ID.make("build")).permissions
const plan = Agent.Info.default(Agent.ID.make("plan")).permissions

describe("browser control permission defaults", () => {
  test("an effect asks, even under the agent's allow-everything default", () => {
    for (const resource of ["open:new.example:443", "click:e4", "type:e7", "press:Enter", "select:e2", "check:e3"]) {
      expect(Permission.evaluate("browser_control", resource, agent).effect).toBe("ask")
    }
  })

  test("reading the page is allowed", () => {
    expect(Permission.evaluate("browser_control", "look", agent).effect).toBe("allow")
  })

  test("plan mode denies the browser's tools, reading included", () => {
    const planRules = [...plan, ...ConfigBrowserControl.planPermissions]
    expect(Permission.evaluate("browser_control", "look", planRules).effect).toBe("deny")
    expect(Permission.evaluate("browser_control", "click:e4", planRules).effect).toBe("deny")
  })

  test("the user's browser deny and ask rules also cover browser control, in the same order", () => {
    const user = [
      { action: "browser", resource: "*", effect: "allow" as const },
      { action: "browser", resource: "look:bad.example", effect: "deny" as const },
      { action: "browser", resource: "click:*", effect: "ask" as const },
    ]
    const rules = ConfigBrowserControl.carryOver([...agent, ...user])
    expect(Permission.evaluate("browser_control", "look:bad.example", rules).effect).toBe("deny")
    expect(Permission.evaluate("browser_control", "click:e4", rules).effect).toBe("ask")
  })

  test("a browser allow never allows browser control, so old saved approvals stay narrow", () => {
    const rules = ConfigBrowserControl.carryOver([{ action: "browser", resource: "*", effect: "allow" }])
    expect(rules.some((rule) => rule.action === "browser_control")).toBe(false)
    expect(Permission.evaluate("browser_control", "open:new.example:443", agent, rules).effect).toBe("ask")
  })

  test("a rule the built-in desktop plugin appends (browser *, deny) does not refuse browser control", () => {
    const appended = { action: "browser", resource: "*", effect: "deny" as const, [PermissionSchema.PLUGIN_RULE]: true }
    const rules = ConfigBrowserControl.carryOver([...agent, appended])
    expect(Permission.evaluate("browser_control", "handoff", rules).effect).toBe("ask")
    expect(Permission.evaluate("browser_control", "look", rules).effect).toBe("allow")
  })
})
