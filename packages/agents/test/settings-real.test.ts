// The settings of a connection, against the real backend (yukioshi-agentd). Runs only when YUKIOSHI_AGENTD_TEST is set,
// with YUKIOSHI_AGENTD set to a built program (cargo build -p yukioshi-agentd). Everything is in a temporary folder, and the
// backend is stopped at the end.
import { describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import { Connection } from "../src/connection"
import { PROTOCOL_VERSION } from "../src/protocol"
import { socketPath } from "../src/socket"
import type { SettingsNotice } from "../src/settings"
import { finishStartedBackend, makeDataDir, removeDataDir } from "./helpers"

const program = process.env.YUKIOSHI_AGENTD
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && program !== undefined
const realTest = enabled ? test : test.skip

const user = { sandbox: true, envKeep: {}, programs: {}, maxRunning: 8, keepRunning: true }

async function helloOf(dataDir: string): Promise<Record<string, unknown>> {
  const connection = await Connection.open(socketPath(dataDir), 1000)
  try {
    return (await connection.call("hello", { protocol_version: PROTOCOL_VERSION }, { timeoutMs: 5000 })) as Record<string, unknown>
  } finally {
    connection.close()
  }
}

describe("the settings of a connection, against the real backend", () => {
  realTest("a connection applies changed settings, and says what counts when", async () => {
    const dataDir = await makeDataDir()
    try {
      // The first connection starts the backend with the user's settings; keep_running keeps it up between connections.
      const first = await connect({ dataDir, program, startIfMissing: true, ...user, allowHosts: [] })
      await first.close()

      const seen: SettingsNotice[][] = []
      const onSettings = (notices: readonly SettingsNotice[]) => seen.push([...notices])
      const looser = await connect({ dataDir, program, startIfMissing: false, ...user, allowHosts: ["x.example"], onSettings })
      await looser.close()
      expect(seen).toEqual([[{ kind: "next_session" }]])
      expect((await helloOf(dataDir)).allow_hosts).toEqual(["x.example"])

      // The same settings again: nothing is sent, nothing is said.
      const again = await connect({ dataDir, program, startIfMissing: false, ...user, allowHosts: ["X.example"], onSettings })
      await again.close()
      expect(seen).toHaveLength(1)

      // A host removed is stricter: said at once, with the terminals to close.
      const stricter = await connect({ dataDir, program, startIfMissing: false, ...user, allowHosts: [], onSettings })
      await stricter.close()
      expect(seen[1]).toEqual([{ kind: "stricter", terminals: true }])
      expect((await helloOf(dataDir)).allow_hosts).toEqual([])

      // keep_running is not applied: the backend keeps the value it started with, and the user is told.
      const off = await connect({ dataDir, program, startIfMissing: false, ...user, keepRunning: false, allowHosts: [], onSettings })
      await off.close()
      expect(seen[2]).toEqual([{ kind: "keep_running", on: false }])
      expect((await helloOf(dataDir)).keep_running).toBe(true)

      // A host the backend does not accept is refused: the old settings stay, and the reason is said.
      const bad = await connect({ dataDir, program, startIfMissing: false, ...user, keepRunning: true, allowHosts: ["bad host!"], onSettings })
      await bad.close()
      expect(seen[3]?.[0]?.kind).toBe("refused")
      expect((await helloOf(dataDir)).allow_hosts).toEqual([])
    } finally {
      await finishStartedBackend(dataDir).catch(() => undefined)
      await removeDataDir(dataDir)
    }
  })
})
