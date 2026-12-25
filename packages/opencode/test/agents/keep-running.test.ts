import { describe, expect, test } from "bun:test"
import type { AgentsClient, ConnectOptions } from "@yukioshi/agents"
import { openClient } from "../../src/agents/client"

// A backend started by the client gets the keepRunning setting of the user's configuration.

function recordingConnect() {
  const seen: ConnectOptions[] = []
  const connect = async (options: ConnectOptions) => {
    seen.push(options)
    return {} as AgentsClient
  }
  return { seen, connect }
}

describe("openClient", () => {
  test("keepRunning is passed to the backend when this call starts it", async () => {
    const { seen, connect } = recordingConnect()
    await openClient({ connect, keepRunning: true })
    expect(seen[0]?.keepRunning).toBe(true)
  })

  test("without the setting the backend is started as before", async () => {
    const { seen, connect } = recordingConnect()
    await openClient({ connect })
    expect(seen[0]?.keepRunning).toBeUndefined()
    expect(seen[0]?.startIfMissing).toBe(true)
  })
})
