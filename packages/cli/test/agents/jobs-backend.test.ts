// `yukioshi jobs` against the fake backend of packages/agents: the words reach the backend as the right calls.
import { socketRoot } from "../../../core/test/fixture/tmpdir"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { connect, type AgentsClient } from "@yukioshi/agents"
import { socketPath } from "@yukioshi/agents/socket"
import { startFakeBackend, type FakeBackend } from "@yukioshi/agents/testing"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { runJobs } from "../../src/agents/jobs"

const settings = {
  enabled: true, reservePercent: 10, keepRunning: false, requireAgentSandbox: false, sandbox: true, envKeep: {}, maxRunning: 8,
  limits: { minutes: 30, turns: 50, costUsd: null }, programs: {},
} as Settings

const job = { id: "job-1", agent: "claude", state: "running", requests: [], title: null, error: null, cwd: "/project", worktree: null }

let dataDir: string
// The code the fake backend answers job.rename with, when a test wants an older backend or a refusal.
let renameError: number | undefined
let backend: FakeBackend | undefined
let client: AgentsClient | undefined

beforeEach(async () => {
  dataDir = await fs.mkdtemp(path.join(socketRoot(), "yukioshi-jobs-"))
  await fs.mkdir(path.join(dataDir, "agents"), { recursive: true })
  backend = await startFakeBackend({
    socket: socketPath(dataDir),
    handlers: {
      "job.start": () => job,
      "job.list": () => [job],
      "job.get": () => job,
      "job.rename": (params) => {
        if (renameError !== undefined) throw Object.assign(new Error("refused"), { rpcCode: renameError })
        return { ...job, title: (params as { title: string }).title }
      },
      "agents.list": () => [],
      "session.list": () => ({ agent_lists: true, sessions: [{ id: "s1", title: "first", updated: null }] }),
    },
  })
  client = await connect({ dataDir, startIfMissing: false })
})

afterEach(async () => {
  await client?.close()
  await backend?.close()
  await fs.rm(dataDir, { recursive: true, force: true })
})

function run(words: string[]) {
  const out: string[] = []
  const err: string[] = []
  return runJobs(words, {
    client: client!,
    settings,
    directory: "/project",
    isTerminal: false,
    out: (text) => out.push(text),
    err: (text) => err.push(text),
  }).then((code) => ({ code, out: out.join("\n"), err: err.join("\n") }))
}

describe("yukioshi jobs with the fake backend", () => {
  test("run starts one job and prints it", async () => {
    const result = await run(["run", "claude", "fix", "the", "tests"])
    expect(result.code, result.err).toBe(0)
    expect(backend!.calls.map((call) => call.method)).toContain("job.start")
    expect(result.out).toContain("job-1")
  })

  test("list reads the jobs of the backend, as JSON with --json", async () => {
    const result = await run(["list", "--json"])
    expect(result.code, result.err).toBe(0)
    expect(backend!.calls.map((call) => call.method)).toContain("job.list")
    expect(JSON.parse(result.out)).toEqual([job])
  })

  test("rename takes the words after the job id as the title, and prints the job", async () => {
    const result = await run(["rename", "job-1", "Fix", "the", "build"])
    expect(result.code, result.err).toBe(0)
    expect(backend!.calls.find((call) => call.method === "job.rename")?.params).toEqual({ job: "job-1", title: "Fix the build" })
    expect(result.out).toContain("Fix the build")
  })

  test("rename of a job of another folder is refused before the rename is sent", async () => {
    const out: string[] = []
    const err: string[] = []
    const code = await runJobs(["rename", "job-1", "Other"], {
      client: client!,
      settings,
      directory: "/elsewhere",
      isTerminal: false,
      out: (text) => out.push(text),
      err: (text) => err.push(text),
    })
    expect(code).toBe(1)
    expect(err.join("\n")).toContain("No job job-1 in this project.")
    expect(backend!.calls.map((call) => call.method)).not.toContain("job.rename")
  })

  test("an older backend without job.rename gets a plain message, not the raw error", async () => {
    renameError = -32601
    try {
      const result = await run(["rename", "job-1", "Old"])
      expect(result.code).toBe(1)
      expect(result.err).toContain("older and cannot rename jobs")
    } finally {
      renameError = undefined
    }
  })

  test("--pick without a terminal prints the sessions and ends with exit 2", async () => {
    const result = await run(["run", "claude", "x", "--pick"])
    expect(result.code).toBe(2)
    expect(result.out).toContain("s1")
    expect(result.err).toContain("--pick needs a terminal")
    expect(backend!.calls.map((call) => call.method)).not.toContain("job.start")
  })
})
