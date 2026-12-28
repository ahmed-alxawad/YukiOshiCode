import { expect } from "bun:test"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { connect } from "@yukioshi/agents"
import { ensureAgentsDir, socketPath } from "@yukioshi/agents/socket"
import { startFakeBackend, type FakeBackend } from "@yukioshi/agents/testing"
import type { JobInfo, JobSpec } from "@yukioshi/agents/types"
import { Program } from "@yukioshi/core/background-agents/backend"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { socketRoot, tmpdirScoped } from "../../core/test/fixture/tmpdir"
import { it } from "../../core/test/lib/effect"
import { createAgentSession } from "../../tui/src/agents/session"
import { serverAgentHost } from "../../tui/src/agents/server-host"
import { noticeOfEvent } from "../../tui/src/agents/host"
import type { AgentNotice } from "../../tui/src/agents/notices"
import { serveRoutes } from "./fixture/routes"

// The whole path with the fake backend: the server is on (setup and settings through its routes), the TUI starts a
// job on the backend, the job asks a question, the question is answered, and the job finishes. The TUI's notices
// come from its own event loop on the backend; the server's setup decides whether the job may start at all.

const job = (state: JobInfo["state"], cwd: string, lastSeq: number): JobInfo =>
  ({
    id: "job-1",
    client_id: "client-1",
    title: "fix the tests",
    agent: "claude",
    model: null,
    state,
    cwd,
    worktree: null,
    parent: null,
    native_session_id: null,
    created: 1,
    updated: 1,
    last_seq: lastSeq,
    requests: [],
  }) as unknown as JobInfo

// Waits until the condition holds, up to a few seconds: the TUI's watch and the backend's events run on their own.
const until = (condition: () => boolean) =>
  Effect.promise(async () => {
    const end = Date.now() + 5000
    while (!condition() && Date.now() < end) await new Promise((resolve) => setTimeout(resolve, 20))
  })

it.live("a job started by the TUI host asks a question, is answered, and gives a finished notice", () =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped("background-agents-e2e-", socketRoot())
    const dataDir = path.join(tmp.path, "agents-data")
    const stateDir = path.join(tmp.path, "state")
    yield* Effect.promise(async () => {
      await mkdir(stateDir, { recursive: true })
      await ensureAgentsDir(dataDir)
      await ProjectTrust.grant(await ProjectTrust.canonical(tmp.path), stateDir)
    })

    let state: JobInfo["state"] = "working"
    const answers: unknown[] = []
    const backend: FakeBackend = yield* Effect.promise(() =>
      startFakeBackend({
        socket: socketPath(dataDir),
        handlers: {
          "job.list": () => [],
          "job.result": () => ({ text: "finished" }),
          "job.start": () => job("working", tmp.path, 0),
          "job.get": () => job(state, tmp.path, 0),
          "job.answer": (params) => {
            answers.push(params)
            state = "working"
            return job("working", tmp.path, 2)
          },
        },
      }),
    )
    yield* Effect.addFinalizer(() => Effect.promise(() => backend.close()))

    const program: Program = { embedded: { file: "unused", sha256: "", version: "test" }, dataDir }
    const server = yield* serveRoutes(
      {
        password: "secret",
        app: { name: "test", version: "1.2.3", channel: "test" },
        database: { path: path.join(tmp.path, "yukioshi.db") },
        models: { fetch: false },
        fs: { filewatcher: false },
        config: { directory: tmp.path },
      },
      [
        Global.node.replace(
          Global.layerWith({
            data: path.join(tmp.path, "data"),
            cache: path.join(tmp.path, "cache"),
            config: path.join(tmp.path, "config"),
            state: stateDir,
            tmp: path.join(tmp.path, "tmp"),
            bin: path.join(tmp.path, "cache", "bin"),
            log: path.join(tmp.path, "data", "log"),
            repos: path.join(tmp.path, "data", "repos"),
          }),
        ),
      ],
    ).pipe(Effect.provideService(Program, program))
    const auth = `Basic ${btoa("yukioshi:secret")}`
    const fetchServer = (input: string | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers)
      headers.set("host", "127.0.0.1:4096")
      headers.set("authorization", auth)
      return server.fetch(input, { ...init, headers })
    }
    const host = serverAgentHost({ url: "http://127.0.0.1:4096" }, tmp.path, fetchServer)

    // Server on: the setup for a job of this folder is enabled with the agent's policy.
    const setup = yield* Effect.promise(() => host.setup("claude", undefined))
    expect(setup.enabled).toBe(true)

    // The notices the TUI shows for job changes come from the server's job events, as in the TUI context.
    const notices: AgentNotice[] = []
    const unsubscribe = host.events((event) => {
      const notice = noticeOfEvent(event)
      if (notice) notices.push(notice)
    })
    yield* Effect.addFinalizer(() => Effect.sync(unsubscribe))
    const session = createAgentSession({
      connect,
      dataDir,
      notify: () => {},
      backend: () => host.backend(),
      jobNotices: false,
    })
    yield* Effect.addFinalizer(() => Effect.promise(() => session.close()))

    const client = yield* Effect.promise(() => session.client())
    // The watch subscribes to the backend's events before the job's events come.
    yield* until(() => backend.calls.some((call) => call.method === "events.subscribe"))
    const spec: JobSpec = {
      client_id: "client-1",
      agent: "claude",
      prompt: "fix the tests",
      cwd: tmp.path,
      policy: setup.policy,
      limits: { minutes: setup.limits.minutes, turns: setup.limits.turns, cost_usd: setup.limits.costUsd },
      session: "fresh",
    }
    const started = yield* Effect.promise(() => client.call("job.start", spec))
    expect(started.id).toBe("job-1")

    // The job asks a question and waits for the user.
    state = "waiting"
    backend.emit({
      seq: 1,
      job: "job-1",
      time: 1,
      type: "request",
      id: "req-1",
      kind: "question",
      title: "Which file?",
      detail: null,
      action: null,
      target: null,
      options: [],
    } as never)
    backend.emit({ seq: 2, job: "job-1", time: 2, type: "state", state: "waiting" } as never)
    yield* until(() => notices.some((notice) => notice.title === "Agent needs an answer"))
    expect(notices.map((notice) => notice.title)).toContain("Agent needs an answer")

    // The user answers, and the job finishes.
    yield* Effect.promise(() =>
      client.call("job.answer", { job: "job-1", request: "req-1", answer: { decision: "reply", text: "src/a.ts" } }),
    )
    expect(answers).toEqual([{ job: "job-1", request: "req-1", answer: { decision: "reply", text: "src/a.ts" } }])
    state = "done"
    backend.emit({ seq: 3, job: "job-1", time: 3, type: "state", state: "done" } as never)
    yield* until(() => notices.some((notice) => notice.variant === "success"))
    const finished = notices.find((notice) => notice.variant === "success")
    expect(finished?.title).toBe("Agent job done")
  }),
)
