import { describe, expect, test } from "bun:test"
import { mkdtempSync, writeFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect, Exit } from "effect"
import type { AgentsClient } from "@yukioshi/agents"
import { PausedError, pauseFileOf, pausedClient, readPause, refusalWhilePaused, writePause } from "../../src/background-agents/pause"
import { run } from "../../src/background-agents/run"
import type { Settings } from "../../src/background-agents/interface"

const paused = { paused: true, since: "2026-12-27T01:00:00.000Z" }

describe("pause", () => {
  test("new work is refused while paused; running jobs keep their own actions", () => {
    for (const action of ["start", "send", "resume"]) {
      expect(refusalWhilePaused(action, paused)).toContain("paused since 2026-12-27T01:00:00.000Z")
    }
    for (const action of ["stop", "status", "result", "wait", "answer", "list", "usage"]) {
      expect(refusalWhilePaused(action, paused)).toBeUndefined()
    }
    expect(refusalWhilePaused("start", { paused: false })).toBeUndefined()
  })

  test("a missing file is not paused; a damaged file is paused; a written state reads back", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "yuki-pause-"))
    try {
      expect(await readPause(dataDir)).toEqual({ paused: false })
      await writePause(dataDir, true, new Date("2026-12-27T01:00:00.000Z"))
      expect(await readPause(dataDir)).toEqual(paused)
      await writePause(dataDir, false)
      expect(await readPause(dataDir)).toEqual({ paused: false })
      writeFileSync(pauseFileOf(dataDir), "{not json")
      expect(await readPause(dataDir)).toEqual({ paused: true })
    } finally {
      rmSync(dataDir, { recursive: true, force: true })
    }
  })

  test("the run refuses a start and a resume while paused, before any call to the backend", async () => {
    const calls: string[] = []
    const client = { call: async (method: string) => (calls.push(method), {}), events: () => (async function* () {})(), close: async () => {} } as unknown as AgentsClient
    const context = { client, directory: "/project", settings: {} as Settings, policyFor: () => Effect.die("no policy"), pause: paused }
    const start = await Effect.runPromiseExit(run(context, { action: "start", prompt: "fix it" }))
    const resume = await Effect.runPromiseExit(run(context, { action: "resume", job: "job-1" }))
    expect(Exit.isFailure(start) && Exit.isFailure(resume)).toBe(true)
    // The reason is the pause's, not a later failure (the policy above dies if the start gets that far).
    expect(String(start)).toContain("paused")
    expect(String(resume)).toContain("paused")
    expect(calls).toEqual([])
  })

  test("the client refuses start, send and resume while paused, and passes the other calls", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "yuki-pause-"))
    try {
      const calls: string[] = []
      const inner = { call: async (method: string) => (calls.push(method), {}), events: () => (async function* () {})(), close: async () => {} } as unknown as AgentsClient
      const client = pausedClient(inner, () => readPause(dataDir))
      await writePause(dataDir, true, new Date("2026-12-27T01:00:00.000Z"))
      for (const method of ["job.start", "job.send", "job.resume"]) {
        const error = await (client.call as (m: string, p: unknown) => Promise<unknown>)(method, {}).catch((e: unknown) => e)
        expect(error).toBeInstanceOf(PausedError)
        expect(String((error as Error).message)).toContain("paused since 2026-12-27T01:00:00.000Z")
      }
      await (client.call as (m: string, p: unknown) => Promise<unknown>)("job.list", {})
      await (client.call as (m: string, p: unknown) => Promise<unknown>)("job.stop", { job: "job-1" })
      expect(calls).toEqual(["job.list", "job.stop"])
      await writePause(dataDir, false)
      await (client.call as (m: string, p: unknown) => Promise<unknown>)("job.start", {})
      expect(calls.at(-1)).toBe("job.start")
    } finally {
      rmSync(dataDir, { recursive: true, force: true })
    }
  })
})
