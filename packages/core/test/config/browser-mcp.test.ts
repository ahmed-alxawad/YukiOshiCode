import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Document, Info } from "@yukioshi/schema/config"
import { ConfigBrowser } from "@yukioshi/schema/config/browser"
import { ConfigMCP } from "@yukioshi/schema/config/mcp"
import { Agent } from "@yukioshi/schema/agent"
import { Permission } from "@yukioshi/schema/permission"
import { decide, PLAYWRIGHT_MCP_VERSION } from "../../src/config/plugin/browser-mcp"
import { evaluate } from "../../src/permission"
import { restrict } from "../../src/config/untrusted"
import { normalize } from "../../src/config/normalize"
import type { Deps } from "../../src/browser/find"

const BRAVE = "/usr/sbin/brave-browser"
const TMP = path.join("/data", "yukioshi", "tmp")

function deps(overrides: Partial<Deps> = {}): Deps {
  return {
    platform: "linux",
    env: {},
    exists: (file) => file === BRAVE,
    which: (name) => (name === "npx" ? "/usr/bin/npx" : undefined),
    ...overrides,
  }
}

const doc = (value: { browser?: Partial<ConfigBrowser.Info>; mcp?: ConfigMCP.Info }) =>
  new Document({ type: "document", info: new Info(value as never) })

describe("browser setting", () => {
  test("is off by default: no server and nothing logged", () => {
    expect(decide([doc({})], TMP, deps())).toEqual({})
  })

  test("starts the pinned server when it is on and a browser is installed", () => {
    const result = decide([doc({ browser: { enabled: true } })], TMP, deps())
    expect(result.problem).toBeUndefined()
    expect(result.server).toEqual({
      type: "local",
      command: expect.arrayContaining(["npx", "-y", `@playwright/mcp@${PLAYWRIGHT_MCP_VERSION}`, "--isolated"]),
    })
  })

  test("reports why it cannot start, so that the log says what to do", () => {
    const result = decide([doc({ browser: { enabled: true } })], TMP, deps({ exists: () => false }))
    expect(result.server).toBeUndefined()
    expect(result.problem).toContain("browser.executable")
  })

  test("a server the user named browser wins, and nothing is logged for it", () => {
    const mcp = new ConfigMCP.Info({ servers: { browser: { type: "local", command: ["my-browser"] } } })
    expect(decide([doc({ browser: { enabled: true }, mcp })], TMP, deps({ exists: () => false }))).toEqual({})
  })

  test("an old config that names firefox still loads, with a diagnostic for the browser setting", () => {
    const result = normalize({ browser: { enabled: true, engine: "firefox" }, model: "anthropic/claude-haiku-5-5" })
    expect(result.type).toBe("normalized")
    expect(result.diagnostics.some((item) => item.kind === "invalid" && item.path[0] === "browser")).toBe(true)
    expect(result.diagnostics.find((item) => item.kind === "removed")?.message).toContain("use brave, chrome")
  })

  test("an untrusted project may not switch it on, set an executable or open private addresses", () => {
    const result = restrict({ browser: { enabled: true, executable: "/tmp/evil", allow_private: true } })
    expect(result.info.browser).toBeUndefined()
    expect(result.removed.browser).toEqual({ enabled: true, executable: "/tmp/evil", allow_private: true })
  })
})

describe("browser tools permissions with the real evaluator", () => {
  const base = Agent.Info.default(Agent.ID.make("build")).permissions
  const plan: Permission.Ruleset = [...base, ...ConfigBrowser.planPermissions]
  const explore: Permission.Ruleset = [...base, { action: "*", resource: "*", effect: "deny" }]
  const reads = (rules: Permission.Ruleset) => evaluate("browser_browser_navigate", "*", rules).effect
  const acts = (rules: Permission.Ruleset) => evaluate("browser_browser_click", "*", rules).effect

  test("reading a page is allowed and acting on it asks, for every agent", () => {
    expect(reads(base)).toBe("allow")
    expect(evaluate("browser_browser_snapshot", "*", base).effect).toBe("allow")
    expect(acts(base)).toBe("ask")
    expect(evaluate("browser_browser_some_future_tool", "*", base).effect).toBe("ask")
  })

  test("the agents that deny every tool keep denying the browser tools", () => {
    expect(reads(explore)).toBe("deny")
    expect(acts(explore)).toBe("deny")
  })

  test("plan mode neither reads nor acts on pages", () => {
    expect(reads(plan)).toBe("deny")
    expect(acts(plan)).toBe("deny")
  })

  test("a user rule after the base permissions wins, also in plan mode", () => {
    const user: Permission.Rule = { action: "browser_browser_*", resource: "*", effect: "allow" }
    expect(acts([...base, user])).toBe("allow")
    expect(acts([...plan, user])).toBe("allow")
  })

})
