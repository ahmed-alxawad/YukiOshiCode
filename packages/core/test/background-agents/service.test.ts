import { describe, expect, test } from "bun:test"
import { Effect, Exit } from "effect"
import { make } from "../../src/background-agents/service"
import { parseSettings } from "../../src/background-agents/settings"
import { job, standIn } from "./stand-in"

const settings = () => {
  const parsed = parseSettings(undefined)
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

describe("BackgroundAgents service", () => {
  test("list keeps the folder's jobs unless all is asked for", async () => {
    const mine = job({ id: "job-1", cwd: "/work/project", worktree: null })
    const other = job({ id: "job-2", cwd: "/elsewhere", worktree: null })
    const { client, calls } = standIn({ "job.list": [mine, other], "agents.list": [mine, other] } as never)
    const service = make({
      follow: () => Effect.void,
      settings: Effect.succeed(settings()),
      available: true,
      directory: "/work/project",
      trusted: false,
      open: async () => client,
    })
    const jobs = await Effect.runPromise(service.list())
    // The unfinished jobs and the newest finished ones are two pages of job.list; no other method is called.
    expect(calls.every((call) => call.method === "job.list")).toBe(true)
    expect(jobs.map((item) => item.id)).toEqual(["job-1"])
    const every = await Effect.runPromise(service.list({ all: true }))
    expect(every.map((item) => item.id)).toEqual(["job-1", "job-2"])
  })

  test("trust is read when asked, so a grant or a revoke made while the service runs counts", async () => {
    const { client } = standIn({ "job.list": [] } as never)
    let trustedNow = false
    const service = make({
      follow: () => Effect.void,
      settings: Effect.succeed(settings()),
      available: true,
      directory: "/work/project",
      trusted: () => Promise.resolve(trustedNow),
      open: async () => client,
    })
    expect(await service.isTrusted()).toBe(false)
    trustedNow = true
    expect(await service.isTrusted()).toBe(true)
    trustedNow = false
    expect(await service.isTrusted()).toBe(false)
  })

  test("a settings error reaches the caller and no backend is opened", async () => {
    let opened = false
    const service = make({
      follow: () => Effect.void,
      available: true,
      settings: Effect.fail({ _tag: "BackgroundAgentsError", message: "bad limit" }),
      directory: "/work/project",
      trusted: false,
      open: async () => {
        opened = true
        throw new Error("unreachable")
      },
    })
    const exit = await Effect.runPromiseExit(service.list())
    expect(Exit.isFailure(exit)).toBe(true)
    expect(opened).toBe(false)
  })
})
