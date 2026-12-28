import { describe, expect, test } from "bun:test"
import { parseSettings } from "../../src/background-agents/settings"

// The container protection is the user's own choice: off unless an engine and its image are both set.
describe("background_agents.vm", () => {
  test("off when the user sets nothing", () => {
    const parsed = parseSettings(undefined)
    expect(parsed.ok && parsed.value.vm).toEqual({ engine: "off" })
  })

  test("an engine with its image is passed on, with the image trimmed", () => {
    const parsed = parseSettings({ vm: { engine: "docker", image: " yukioshi-agents:1.0 " } } as never)
    expect(parsed.ok && parsed.value.vm).toEqual({ engine: "docker", image: "yukioshi-agents:1.0" })
  })

  test("engine off alone is fine", () => {
    const parsed = parseSettings({ vm: { engine: "off" } } as never)
    expect(parsed.ok && parsed.value.vm).toEqual({ engine: "off" })
  })

  test("an engine without an image is refused with a message, never started open", () => {
    const parsed = parseSettings({ vm: { engine: "podman" } } as never)
    expect(parsed.ok).toBe(false)
    expect(!parsed.ok && parsed.message).toContain("vm.image is not set")
  })

  test("an empty image counts as none", () => {
    const parsed = parseSettings({ vm: { engine: "docker", image: "   " } } as never)
    expect(parsed.ok).toBe(false)
  })

  test("an image without an engine, or with engine off, is refused", () => {
    expect(parseSettings({ vm: { image: "x" } } as never).ok).toBe(false)
    const off = parseSettings({ vm: { engine: "off", image: "x" } } as never)
    expect(!off.ok && off.message).toContain("vm.engine is off")
  })

  test("an unknown engine is refused", () => {
    const parsed = parseSettings({ vm: { engine: "kubernetes", image: "x" } } as never)
    expect(parsed.ok).toBe(false)
  })
})
