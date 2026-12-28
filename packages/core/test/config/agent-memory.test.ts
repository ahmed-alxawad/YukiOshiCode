import { describe, expect, test } from "bun:test"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"

describe("agent memory in legacy agent config", () => {
  test("memory survives the legacy agent map next to a legacy permission rule", () => {
    const result = ConfigNormalize.normalize({
      agent: { reviewer: { memory: "user", permission: { bash: "deny" } } },
    })
    if (result.type !== "normalized") throw new Error("expected normalized config")
    const agents = result.encoded.agents as Record<string, { memory?: string; permissions?: unknown[] }> | undefined
    const agent = agents?.reviewer
    expect(agent?.memory).toBe("user")
    expect(agent?.permissions).toEqual(expect.arrayContaining([expect.objectContaining({ action: "shell", effect: "deny" })]))
  })
})
