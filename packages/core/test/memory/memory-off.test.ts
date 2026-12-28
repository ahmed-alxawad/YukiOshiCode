import { expect, test } from "bun:test"
import { MemorySettings } from "../../src/memory/settings"
import { MemoryTools } from "../../src/tool/plugin/memory"

const agentDocument = {
  type: "document",
  info: { agents: { reviewer: { memory: "project" } } },
} as never

test("memory is off by default, and an agent's memory setting does not switch it on", () => {
  expect(MemorySettings.settings([]).enabled).toBe(false)
  expect(MemoryTools.offered([agentDocument])).toBe(false)
  expect(MemoryTools.offered([])).toBe(false)
})

test("only the user's memory switch turns memory and its tools on", () => {
  const on = { type: "document", info: { memory: { enabled: true } } } as never
  expect(MemoryTools.offered([agentDocument, on])).toBe(true)
})
