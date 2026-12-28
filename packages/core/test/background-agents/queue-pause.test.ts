import { describe, expect, test } from "bun:test"
import { AgentsError, type AgentsClient } from "@yukioshi/agents"
import { holdQueueOnConnect, queuePauseText, setQueuePause } from "../../src/background-agents/queue-pause"

function fakeClient(fail?: AgentsError): { client: AgentsClient; calls: string[] } {
  const calls: string[] = []
  const client = {
    call: async (method: string) => {
      calls.push(method)
      if (fail) throw fail
      return { queue_paused: method === "jobs.pause" }
    },
    events: () => (async function* () {})(),
    close: async () => {},
  } as unknown as AgentsClient
  return { client, calls }
}

describe("queue pause", () => {
  test("pause and unpause call the backend's queue methods", async () => {
    const { client, calls } = fakeClient()
    await setQueuePause(client, true)
    await setQueuePause(client, false)
    expect(calls).toEqual(["jobs.pause", "jobs.resume_queue"])
  })

  test("a connect holds the backend's queue only when the user paused, and never resumes it", async () => {
    const paused = fakeClient()
    await holdQueueOnConnect(paused.client, true)
    expect(paused.calls).toEqual(["jobs.pause"])
    const free = fakeClient()
    await holdQueueOnConnect(free.client, false)
    expect(free.calls).toEqual([])
  })

  test("an older backend without the methods says that queued work may still start", async () => {
    const old = new AgentsError("rpc", "method not found", { rpcCode: -32601 })
    expect(queuePauseText(old, true)).toContain("may still start")
    expect(queuePauseText(old, false)).toBeUndefined()
  })

  test("a refusal of the caller is named, not shown as a crash", async () => {
    const refused = new AgentsError("rpc", "not allowed", { rpcCode: -32002 })
    expect(queuePauseText(refused, true)).toContain("only your own terminal")
  })

  test("a connect does not throw when the backend refuses the hold", async () => {
    const refused = fakeClient(new AgentsError("rpc", "not allowed", { rpcCode: -32002 }))
    await expect(holdQueueOnConnect(refused.client, true)).resolves.toBeUndefined()
  })
})
