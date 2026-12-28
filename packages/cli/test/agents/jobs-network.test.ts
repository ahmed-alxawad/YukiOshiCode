import { expect, test } from "bun:test"
import type { AgentsClient } from "@yukioshi/agents"
import { runJobs, type JobsDeps } from "../../src/agents/jobs"

// A job started with network off: `--network` on resume may widen it only after the user's yes at a terminal.
function deps(isTerminal: boolean, yes: boolean) {
  const calls: { method: string; params: Record<string, unknown> }[] = []
  const errors: string[] = []
  const info = { id: "job-1", cwd: "/work", network: "off", state: "stopped", agent: "claude", title: null, error: null, requests: [] }
  const client = {
    call: async (method: string, params: Record<string, unknown>) => {
      calls.push({ method, params })
      return info
    },
  } as unknown as AgentsClient
  const value = {
    client,
    settings: { enabled: true, network: "service", limits: {} },
    directory: "/work",
    isTerminal,
    out: () => {},
    err: (text: string) => errors.push(text),
    confirm: async () => yes,
  } as unknown as JobsDeps
  return { value, calls, errors }

}

const resumed = (calls: { method: string; params: Record<string, unknown> }[]) =>
  calls.find((call) => call.method === "job.resume")?.params

test("a wider network is not sent without the user's yes", async () => {
  for (const [isTerminal, yes] of [[true, false], [false, true]] as const) {
    const { value, calls } = deps(isTerminal, yes)
    expect(await runJobs(["resume", "job-1", "--network", "service"], value)).not.toBe(0)
    expect(resumed(calls)).toBeUndefined()
  }
})

test("after the yes, the resume says that the user widened it", async () => {
  const { value, calls } = deps(true, true)
  expect(await runJobs(["resume", "job-1", "--network", "service"], value)).toBe(0)
  expect(resumed(calls)).toMatchObject({ widen_network: true, policy: { network: "service" } })
})

test("a resume without the option asks for nothing", async () => {
  const { value, calls, errors } = deps(true, false)
  expect(await runJobs(["resume", "job-1"], value)).toBe(0)
  expect(resumed(calls)?.widen_network).toBeUndefined()
  expect(errors).toEqual([])
})
