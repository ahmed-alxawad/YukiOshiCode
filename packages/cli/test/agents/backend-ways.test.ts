// The three ways that start or connect to the agent backend (the cli, the TUI through the server, and the core service
// with its server route) must pass the user's settings to the backend in the same arguments.
import { describe, expect, test } from "bun:test"
import { Schema } from "effect"
import type { ConnectOptions } from "@yukioshi/agents"
import { openClient } from "@yukioshi/core/background-agents/client"
import { Settings as SettingsRoute } from "@yukioshi/protocol/groups/background-agents"
import { backendArguments } from "@yukioshi/agents/start"
import { backendOptionsOf, type BackendOptions } from "@yukioshi/core/background-agents/backend"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { settingsWire } from "../../../server/src/handlers/background-agents"
import { serverAgentHost } from "../../../tui/src/agents/server-host"
import { backendFlags } from "../../src/agents/backend-args"

const dataDir = "/data"

const settings: Settings = {
  enabled: true,
  reservePercent: 10,
  keepRunning: true,
  requireAgentSandbox: true,
  sandbox: false,
  vm: { engine: "docker", image: "redis:7" },
  envKeep: { claude: ["MY_TOKEN_NAME"] },
  maxRunning: 3,
  limits: { minutes: 30, turns: 50, costUsd: null },
  programs: { codex: "/opt/codex/bin/codex" },
  network: "service",
  allowHosts: ["api.example.com"],
}


/** The server's answer as it leaves the server: the route's schema drops every field it does not name. */
const routeAnswer = (value: Settings) =>
  Schema.encodeUnknownSync(SettingsRoute)(settingsWire(value, { available: true, embedded: null }))

const overServer = (body: unknown) =>
  serverAgentHost({ url: "http://127.0.0.1:1" }, undefined, async () =>
    new Response(JSON.stringify({ data: body }), { headers: { "content-type": "application/json" } }),
  )

describe("the backend is started with the same settings however it is started", () => {
  test("the cli, the TUI through the server, and the core service pass every setting", async () => {
    // What the core service and the cli's jobs command hand to connect.
    let core: ConnectOptions | undefined
    await openClient({
      dataDir,
      embedded: null,
      connect: async (options) => {
        core = options
        return {} as never
      },
      backend: backendOptionsOf(settings),
    })
    const tui: BackendOptions = await overServer(routeAnswer(settings)).backend()

    // Compared as whole objects, so that a setting added later is covered without a change here.
    expect(core).toMatchObject(backendOptionsOf(settings))
    expect(tui).toMatchObject(backendOptionsOf(settings))
    expect(routeAnswer(settings).reservePercent).toBe(settings.reservePercent)

    const args = backendArguments({ dataDir, ...backendOptionsOf(settings) })
    expect(backendFlags(settings, dataDir)).toEqual(args)
    expect(backendArguments({ dataDir, ...tui })).toEqual(args)
    expect(backendArguments({ ...core!, dataDir })).toEqual(args)
    for (const flag of ["--agent-sandbox", "--require-agent-sandbox", "--agent-vm", "--vm-image", "--allow-host", "--env-keep"]) {
      expect(args).toContain(flag)
    }
  })

  test("the TUI gets no options, and says why, when a protection setting is missing or unreadable", async () => {
    const good = routeAnswer(settings) as Record<string, unknown>
    for (const [field, value] of [
      ["sandbox", undefined],
      ["requireAgentSandbox", undefined],
      ["allowHosts", undefined],
      ["envKeep", undefined],
      ["vm", undefined],
      ["vm", { engine: "chroot" }],
      ["vm", { engine: "docker" }],
    ] as const) {
      await expect(overServer({ ...good, [field]: value }).backend()).rejects.toThrow("the agent backend is not started")
    }
  })
})
