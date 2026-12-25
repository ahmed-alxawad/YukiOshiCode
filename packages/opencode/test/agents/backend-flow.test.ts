import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { connect, type AgentsClient, type Event } from "@yukioshi/agents"
import { ensureAgentsDir, socketPath } from "@yukioshi/agents/socket"
import { startFakeBackend, type FakeBackend } from "@yukioshi/agents/testing"
import { followJob, type Notice } from "../../src/agents/notify"
import { parseRequest } from "../../src/agents/request"
import { run, type RunContext } from "../../src/agents/run"
import { parseSettings } from "../../src/agents/settings"
import { job } from "./stand-in"

// The whole flow against the fake backend of @yukioshi/agents/testing, over the real socket and client:
// start, a request from the agent, the notice for it, the answer, the end and the result.

let dataDir: string
let backend: FakeBackend | undefined
let client: AgentsClient | undefined

const directory = "/project"
const settings = () => {
  const parsed = parseSettings(undefined)
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

beforeEach(async () => {
  dataDir = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-agents-"))
  await ensureAgentsDir(dataDir)
})

afterEach(async () => {
  await client?.close()
  await backend?.close()
  client = undefined
  backend = undefined
  await fs.rm(dataDir, { recursive: true, force: true })
})

async function start(handlers: Record<string, (params: unknown) => unknown>) {
  backend = await startFakeBackend({
    socket: socketPath(dataDir),
    handlers: {
      "agents.list": () => [],
      "job.get": () => job({ cwd: directory, last_seq: 0 }),
      "job.result": () => ({ job: "job-1", state: "done", text: "fixed", structured: null, files: [], tokens: {}, error: null }),
      "job.answer": () => job({ cwd: directory }),
      // The start below has no agent, so the backend plans it first, with the reserve of the settings.
      "plan.preview": () => ({ agent: "claude", model: null, effort: null, reason: "the only agent", others: [] }),
      ...handlers,
    },
  })
  client = await connect({ dataDir, startIfMissing: false })
  return client
}

function context(c: AgentsClient): RunContext {
  return {
    client: c,
    directory,
    settings: settings(),
    policyFor: () => Effect.succeed({ access: "project", network: false, rules: [] }),
  }
}

const requestEvent = (seq: number): Event =>
  ({
    seq,
    job: "job-1",
    time: 0,
    type: "request",
    id: "req-7",
    kind: "permission",
    title: "run the tests",
    detail: null,
    action: "command",
    target: "bun test",
    options: [],
  }) as Event

const endEvent = (seq: number): Event => ({ seq, job: "job-1", time: 0, type: "state", state: "done" }) as Event

describe("agents against the backend", () => {
  test("start, request, notice, answer, end and result", async () => {
    const c = await start({
      "job.start": () => job({ id: "job-1", cwd: directory, state: "working" }),
    })
    const ctx = context(c)
    const started = await Effect.runPromise(run(ctx, await Effect.runPromise(parseRequest({ action: "start", prompt: "fix" }))))
    expect(started).toMatchObject({ id: "job-1" })

    const notices: Notice[] = []
    const follow = followJob({
      client: c,
      job: "job-1",
      after: 0,
      signal: new AbortController().signal,
      notify: (notice) => notices.push(notice),
    })
    backend!.emit(requestEvent(1))
    backend!.emit(endEvent(2))
    const progress = await follow
    expect(progress).toEqual({ after: 2, ended: true })
    expect(notices.map((notice) => notice.title)).toEqual(["Agent needs an answer", "Agent job ended"])
    expect(notices[0].message).toContain("yukioshi agents answer job-1 req-7 allow|deny|reply")

    const answered = await Effect.runPromise(
      run(ctx, await Effect.runPromise(parseRequest({ action: "answer", job: "job-1", request: "req-7", decision: "allow" }))),
    )
    expect(answered).toMatchObject({ id: "job-1" })
    expect(backend!.calls.find((call) => call.method === "job.answer")?.params).toEqual({
      job: "job-1",
      request: "req-7",
      answer: { decision: "allow", scope: undefined, option: null, text: null },
    })

    const result = await Effect.runPromise(run(ctx, await Effect.runPromise(parseRequest({ action: "result", job: "job-1" }))))
    expect(result).toMatchObject({ job: "job-1", state: "done", text: "fixed" })
  })

  test("a job of another project is refused before anything is sent to it", async () => {
    const c = await start({ "job.get": () => job({ id: "job-2", cwd: "/elsewhere" }) })
    const checked = await Effect.runPromise(parseRequest({ action: "stop", job: "job-2" }))
    const outcome = await Effect.runPromiseExit(run(context(c), checked))
    expect(outcome._tag).toBe("Failure")
    expect(backend!.calls.map((call) => call.method)).not.toContain("job.stop")
  })
})
