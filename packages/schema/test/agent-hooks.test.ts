import { expect, test } from "bun:test"
import { Schema } from "effect"
import { Agent } from "../src/agent.js"

// The server copies an agent's hooks, so the copy must encode or the whole agent list fails.
test("an agent with copied hooks still encodes", () => {
  const hooks = { preToolUse: [{ command: "./check.sh" }] }
  const agent = {
    id: Agent.ID.make("guarded"),
    name: Agent.Name.make("guarded"),
    request: { settings: {}, headers: {}, body: {} },
    mode: "primary" as const,
    hidden: false,
    permissions: [],
    hooks: structuredClone(hooks),
  }
  expect(Schema.encodeUnknownSync(Agent.Info)(agent)).toMatchObject({ hooks })
})
