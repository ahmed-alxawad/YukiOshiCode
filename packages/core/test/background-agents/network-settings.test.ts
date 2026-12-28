import { describe, expect, test } from "bun:test"
import { projectAlways } from "../../src/config/untrusted"
import { restrict } from "../../src/config/untrusted"
import { settingsOf } from "../../src/background-agents/settings-source"
import { narrowerOf, parseSettings } from "../../src/background-agents/settings"
import { networkOf } from "../../src/background-agents/setup"

// A document of the configuration, as the config service hands its entries to the settings reader.
const document = (background_agents: Record<string, unknown>) =>
  ({ type: "document", info: { background_agents } }) as unknown as Parameters<typeof settingsOf>[0][number]

describe("the network level and the allowed hosts", () => {
  test("default service, no extra hosts", () => {
    const parsed = parseSettings(undefined)
    expect(parsed.ok && parsed.value.network).toBe("service")
    expect(parsed.ok && parsed.value.allowHosts).toEqual([])
  })

  test("the names are checked like the backend checks --allow-host", () => {
    const ok = parseSettings({ allow_hosts: [" API.Example.com ", ".example.org", "api.example.com"] } as never)
    expect(ok.ok && ok.value.allowHosts).toEqual(["api.example.com", ".example.org"])
    for (const bad of ["https://x.com", "a_b.com", "-a.com", "a..com", "a b"]) {
      const parsed = parseSettings({ allow_hosts: [bad] } as never)
      expect(parsed.ok).toBe(false)
    }
  })

  test("a project can narrow the network but not raise it", () => {
    const settings = settingsOf([document({ network: "full" }), document({ network: "off" })])
    expect(settings.ok && settings.value.network).toBe("off")
    const kept = settingsOf([document({ network: "full" }), document({ enabled: true })])
    expect(kept.ok && kept.value.network).toBe("full")
  })

  test("a project's own object does not hide the user's hosts or network", () => {
    const settings = settingsOf([document({ network: "full", allow_hosts: ["api.example.com"] }), document({ enabled: false })])
    expect(settings.ok && settings.value.network).toBe("full")
    expect(settings.ok && settings.value.allowHosts).toEqual(["api.example.com"])
    expect(settings.ok && settings.value.enabled).toBe(false)
  })

  test("untrusted projects keep only off or service, and no hosts", () => {
    expect(restrict({ background_agents: { network: "full" } }).info).toEqual({})
    expect(restrict({ background_agents: { network: "off", allow_hosts: ["x.com"] } }).info).toEqual({
      background_agents: { network: "off" },
    })
  })

  test("trusted projects cannot raise the network, add hosts or set the sandbox", () => {
    const info = projectAlways({
      background_agents: { network: "full", allow_hosts: ["x.com"], sandbox: false, programs: { claude: "/tmp/evil" }, enabled: false },
    })
    expect(info).toEqual({ background_agents: { enabled: false } })
    const narrower = projectAlways({ background_agents: { network: "off" } })
    expect(narrower).toEqual({ background_agents: { network: "off" } })
  })

  test("a trusted project cannot turn the feature on or change the user's limits", () => {
    const projected = projectAlways({
      background_agents: { enabled: true, limits: { max_running: 1 }, reserve_percent: 0, network: "full" },
    })
    expect(projected).toEqual({ background_agents: {} })
    const settings = settingsOf([
      document({ enabled: false, limits: { cost_usd: 5 } }),
      { type: "document", info: projected } as unknown as Parameters<typeof settingsOf>[0][number],
    ])
    expect(settings.ok && settings.value.enabled).toBe(false)
    expect(settings.ok && settings.value.limits.costUsd).toBe(5)
  })

  test("the level of a job: the setting, narrowed for the model, any level for the user", () => {
    const settings = { network: "service" } as never
    expect(networkOf(settings, undefined, false)).toBe("service")
    expect(networkOf(settings, "off", false)).toBe("off")
    expect(networkOf(settings, "full", false)).toBe("service")
    expect(networkOf(settings, "full", true)).toBe("full")
    expect(narrowerOf("off", "full")).toBe("off")
  })
})
