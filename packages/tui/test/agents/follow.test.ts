import { describe, expect, test } from "bun:test"
import { followJobs } from "../../src/agents/host"
import { fakeHost } from "./fake-host"

describe("following the jobs", () => {
  test("with the feature off, the TUI subscribes to no events and watches no running job", async () => {
    const host = fakeHost({ enabled: false })
    let watched = 0
    const session = { watchRunning: async () => { watched += 1 } }
    const stop = await followJobs(host, session, () => {})
    expect(host.subscribers()).toBe(0)
    expect(watched).toBe(0)
    stop()
  })

  test("with the feature on, the TUI subscribes and watches the running jobs, and stopping unsubscribes", async () => {
    const host = fakeHost({ enabled: true })
    let watched = 0
    const session = { watchRunning: async () => { watched += 1 } }
    const stop = await followJobs(host, session, () => {})
    expect(host.subscribers()).toBe(1)
    expect(watched).toBe(1)
    stop()
    expect(host.subscribers()).toBe(0)
  })
})
