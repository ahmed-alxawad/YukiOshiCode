// Runs the client against the Rust backend itself, which is what the release ships. It needs a
// built program: set YUKIOSHI_AGENTD to its path (cargo build -p yukioshi-agentd).
import { describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import { makeDataDir, finishStartedBackend, removeDataDir } from "./helpers"

const program = process.env.YUKIOSHI_AGENTD
const realTest = program ? test : test.skip

describe("the real backend", () => {
  realTest("answers hello and calls over its transport, then finishes", async () => {
    const dataDir = await makeDataDir()
    try {
      const client = await connect({ dataDir, program, startIfMissing: true })
      expect(Array.isArray(await client.call("agents.list", {}))).toBe(true)
      await client.close()
      await finishStartedBackend(dataDir)
    } finally {
      await removeDataDir(dataDir)
    }
  })
})
