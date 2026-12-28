import { expect, test } from "bun:test"
import { Agent } from "@yukioshi/core/agent"
import * as Mode from "@yukioshi/core/agent/mode"

const info = (id: string, system?: string) => ({ ...Agent.Info.default(Agent.ID.make(id)), system })
const model = [{ id: "low" }, { id: "high" }]

test("reasoning mode uses the high effort of the model when no other effort was chosen", () => {
  expect(String(Mode.variant(info("reasoning"), model, undefined))).toBe("high")
  expect(String(Mode.variant(info("reasoning"), model, "default"))).toBe("high")
  expect(String(Mode.variant(info("reasoning"), model, "low"))).toBe("low")
  expect(Mode.variant(info("reasoning"), [{ id: "low" }], undefined)).toBeUndefined()
  expect(Mode.variant(info("build"), model, undefined)).toBeUndefined()
  expect(Mode.variant(info("reasoning", "My own agent."), model, undefined)).toBeUndefined()
})
