import { describe, expect, test } from "bun:test"
import { ConfigAgentDefinition } from "@yukioshi/core/config/agent-definition"

const decode = (data: Record<string, unknown>) => {
  const outcome = ConfigAgentDefinition.fromFields({ name: "t", data, body: "Body" })
  if (outcome._tag !== "Agent") throw new Error(`rejected: ${outcome.reason}`)
  return outcome
}

describe("agent tool allow-lists from frontmatter", () => {
  test("a comma-separated tools string denies everything, then allows the listed tools", () => {
    const { agent } = decode({ tools: "Read, Grep, Bash" })
    expect(agent.permissions).toEqual([
      { action: "*", resource: "*", effect: "deny" },
      { action: "read", resource: "*", effect: "allow" },
      { action: "grep", resource: "*", effect: "allow" },
      { action: "shell", resource: "*", effect: "allow" },
    ])
  })

  test("a Claude tool allow-list is accepted now, not refused", () => {
    const outcome = ConfigAgentDefinition.fromFields({
      name: "t",
      data: { tools: ["Read", "WebFetch"] },
      body: "Body",
      claude: true,
    })
    expect(outcome._tag).toBe("Agent")
  })

  test("an unknown tool name is allowed by its own name only, never more", () => {
    const { agent } = decode({ tools: "Read, MyCustomTool" })
    expect(agent.permissions).toContainEqual({ action: "mycustomtool", resource: "*", effect: "allow" })
    expect(agent.permissions?.filter((rule) => rule.effect === "allow").map((rule) => rule.action)).toEqual([
      "read",
      "mycustomtool",
    ])
  })

  test("disallowedTools denies after the allow-list (last match wins)", () => {
    const { agent } = decode({ tools: "Read, Bash", disallowedTools: "Bash" })
    expect(agent.permissions?.at(-1)).toEqual({ action: "shell", resource: "*", effect: "deny" })
    expect(agent.permissions).toContainEqual({ action: "read", resource: "*", effect: "allow" })
  })

  test("disallowedTools overrides an explicit allow", () => {
    const { agent } = decode({ permission: { webfetch: "allow" }, disallowedTools: ["WebFetch"] })
    expect(agent.permissions?.at(-1)).toEqual({ action: "webfetch", resource: "*", effect: "deny" })
  })

  test("maxTurns maps to steps unless steps is set", () => {
    expect(decode({ maxTurns: 7 }).agent.steps).toBe(7)
    expect(decode({ steps: 3, maxTurns: 7 }).agent.steps).toBe(3)
  })

  test('permissionMode "plan" denies the writing tools and keeps reading', () => {
    const { agent } = decode({ permissionMode: "plan" })
    const denied = agent.permissions?.filter((rule) => rule.effect === "deny").map((rule) => rule.action) ?? []
    expect(denied).toEqual(expect.arrayContaining(["edit", "shell", "webfetch", "subagent", "skill"]))
    expect(agent.permissions?.some((rule) => rule.action === "read" && rule.effect === "deny")).toBe(false)
  })

  test('permissionMode "acceptEdits" allows edit', () => {
    const { agent } = decode({ permissionMode: "acceptEdits" })
    expect(agent.permissions).toContainEqual({ action: "edit", resource: "*", effect: "allow" })
  })

  test('model "inherit" and Claude aliases leave the model to the parent', () => {
    expect(decode({ model: "inherit" }).agent.model).toBeUndefined()
    for (const alias of ["sonnet", "opus", "haiku"]) {
      expect(decode({ model: alias }).agent.model).toBeUndefined()
    }
  })

  test("a file without these fields gets no permission rules", () => {
    const { agent } = decode({ description: "plain" })
    expect(agent.permissions ?? []).toEqual([])
  })
})

test("an agent file is told about a hook event that will never run", () => {
  const outcome = ConfigAgentDefinition.fromFields({
    name: "t",
    data: { hooks: { PreToolUse: [{ command: "./check.sh" }] } },
    body: "Body",
  })
  expect(outcome).toMatchObject({ notes: ["ignored unknown hook events: PreToolUse"] })
})
