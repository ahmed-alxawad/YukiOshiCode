import { describe, expect, test } from "bun:test"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { backendFlags, backendProgram, runServiceAction, serviceArguments } from "../../src/agents/backend-args"

const settings: Settings = {
  enabled: true,
  reservePercent: 10,
  keepRunning: false, requireAgentSandbox: false,
  sandbox: false,
  vm: { engine: "off" },
  envKeep: { claude: ["MY_TOKEN_NAME"] },
  maxRunning: 3,
  limits: { minutes: 30, turns: 50, costUsd: null },
  programs: { codex: "/opt/codex/bin/codex" },
  network: "service",
  allowHosts: ["api.example.com"],
}

describe("backend flags", () => {
  test("pass the settings to the backend program", () => {
    expect(backendFlags(settings, "/data")).toEqual([
      "--data-dir", "/data", "--max-running", "3", "--program", "codex=/opt/codex/bin/codex",
      "--allow-host", "api.example.com", "--agent-sandbox", "off", "--env-keep", "claude=MY_TOKEN_NAME",
    ])
  })

  test("keep-running follows the setting unless the caller asks otherwise", () => {
    expect(backendFlags({ ...settings, keepRunning: true }, "/data")).toContain("--keep-running")
    expect(backendFlags({ ...settings, keepRunning: true }, "/data", false)).not.toContain("--keep-running")
  })
})

describe("service calls", () => {
  test("install takes the data folder, remove and status do not", () => {
    expect(serviceArguments("install", "/data")).toEqual(["service", "install", "--data-dir", "/data"])
    expect(serviceArguments("remove", "/data")).toEqual(["service", "remove"])
    expect(serviceArguments("status", "/data")).toEqual(["service", "status"])
  })

  test("shows the program's answer, and its failure message", async () => {
    const seen: string[][] = []
    const ok = await runServiceAction("/bin/agentd", "status", "/data", async (_, args) => {
      seen.push(args)
      return { code: 0, output: "installed: no\n" }
    })
    expect(ok).toBe("installed: no")
    expect(seen).toEqual([["service", "status"]])
    await expect(
      runServiceAction("/bin/agentd", "install", "/data", async () => ({ code: 1, output: "unit exists\n" })),
    ).rejects.toThrow("unit exists")
  })
})

describe("backend program", () => {
  const embedded = { file: "yukioshi-agentd", sha256: "ab", version: "2.6.7" }
  test("an explicit program wins over the embedded copy", async () => {
    const program = await backendProgram({ explicit: "/dev/agentd", embedded, dataDir: "/data", install: async () => "never" })
    expect(program).toBe("/dev/agentd")
  })

  test("the embedded copy is installed in the data folder", async () => {
    const program = await backendProgram({ embedded, dataDir: "/data", install: async (_, dir) => `${dir}/bin/agentd` })
    expect(program).toBe("/data/bin/agentd")
  })

  test("a build without a backend says so", async () => {
    await expect(backendProgram({ embedded: null, dataDir: "/data", install: async () => "" })).rejects.toThrow("not included in this build")
  })
})
