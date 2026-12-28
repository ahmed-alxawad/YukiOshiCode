import { describe, expect, test } from "bun:test"
import { pluginSummary } from "../src/plugin/claude-review"

describe("plugin install review", () => {
  test("lists what a Claude Code plugin would install, and what it would not", () => {
    const lines = pluginSummary({
      name: "demo",
      url: "https://example.test/demo.git",
      commands: ["hello"],
      skippedCommands: ["shell"],
      agents: ["writer"],
      skills: ["brainstorm"],
      droppedFields: { writer: ["color"] },
      skippedHooks: [{ event: "stop", command: "make test" }],
      skippedMcp: [{ name: "db", command: "npx db-server" }],
    })
    expect(lines).toEqual([
      "  Commands: hello",
      "  Commands not installed (they run a shell snippet): shell",
      "  Agents: writer",
      "  Skills: brainstorm",
      "  Agent writer: dropped fields (color)",
      "  Hooks (not installed: runs programs):",
      "    stop: make test",
      "  MCP servers (not installed: runs programs):",
      "    db: npx db-server",
    ])
  })

  test("an empty plugin has nothing to list", () => {
    expect(
      pluginSummary({ name: "empty", url: "", commands: [], skippedCommands: [], agents: [], skills: [], droppedFields: {}, skippedHooks: [], skippedMcp: [] }),
    ).toEqual([])
  })
})
