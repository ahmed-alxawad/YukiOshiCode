import { describe, expect, test } from "bun:test"
import { Document, Info } from "@yukioshi/schema/config"
import { ConfigAgent } from "@yukioshi/schema/config/agent"
import { ConfigMemory } from "@yukioshi/schema/config/memory"
import { offered } from "../../src/tool/plugin/memory"
import { MemorySettings } from "../../src/memory/settings"

const document = (memory?: ConfigMemory.Info) =>
  new Document({ type: "document", info: new Info({ ...(memory ? { memory } : {}) }) })

describe("MemorySettings.settings", () => {
  test("memory is off when no config sets it", () => {
    expect(MemorySettings.settings([])).toEqual({ enabled: false })
    expect(MemorySettings.settings([document()])).toEqual({ enabled: false })
  })

  test("a later document overrides only the fields it sets", () => {
    const entries = [
      document(new ConfigMemory.Info({ enabled: true, max_chars: 1000 })),
      document(new ConfigMemory.Info({ max_chars: 2000 })),
    ]
    expect(MemorySettings.settings(entries)).toEqual({ enabled: true, maxChars: 2000 })
  })

  test("a later document can turn memory off", () => {
    const entries = [document(new ConfigMemory.Info({ enabled: true })), document(new ConfigMemory.Info({ enabled: false }))]
    expect(MemorySettings.settings(entries).enabled).toBe(false)
  })
})

describe("memory tools are offered", () => {
  test("only when the user switches memory on; an agent's own memory setting does not switch it on", () => {
    expect(offered([])).toBe(false)
    expect(offered([document(new ConfigMemory.Info({ enabled: true }))])).toBe(true)
    const withAgent = new Document({
      type: "document",
      info: new Info({ agents: { reviewer: new ConfigAgent.Info({ memory: "user" }) } }),
    })
    expect(offered([withAgent])).toBe(false)
  })
})
