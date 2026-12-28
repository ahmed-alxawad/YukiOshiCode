import { expect, test } from "bun:test"
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { spawnSync } from "node:child_process"
import { connect, type AgentsClient } from "@yukioshi/agents"
import { ensureAgentsDir } from "@yukioshi/agents/socket"
import { Program } from "@yukioshi/core/background-agents/backend"
import { Service } from "@yukioshi/core/background-agents/interface"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { Location } from "@yukioshi/core/location"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { AbsolutePath } from "@yukioshi/schema/schema"
import { Context, Effect, type Scope } from "effect"
import { createAgentSession } from "../../tui/src/agents/session"
import { serverAgentHost } from "../../tui/src/agents/server-host"
import { noticeOfEvent } from "../../tui/src/agents/host"
import type { AgentNotice } from "../../tui/src/agents/notices"
import { serveRoutes } from "./fixture/routes"

// The real backend (yukioshi-agentd) with the crate's fake agent (fake-claude-jobs) as `claude`. Runs only when
// YUKIOSHI_AGENTD_TEST is set, with YUKIOSHI_AGENTD (the backend program) and YUKIOSHI_AGENTD_FAKE_CLAUDE (the fake).
// Everything is in a temporary folder; the backend is stopped at the end. The sandbox stays on (its default).

const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

const HANG = JSON.stringify({ hang: true })

type ServerHandle = Effect.Success<ReturnType<typeof serveRoutes>>

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

async function until(condition: () => boolean, label: string, ms = 30_000) {
  const end = Date.now() + ms
  while (!condition()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${label}`)
    await wait(50)
  }
}

test.skipIf(!enabled)(
  "the real backend: started by the TUI host, the tool and the second message, stop, and a restart finds the job",
  async () => {
    const root = await mkdtemp(path.join(tmpdir(), "yukioshi-real-"))
    const dataDir = path.join(root, "agents-data")
    const stateDir = path.join(root, "state")
    const configDir = path.join(root, "config")
    const work = path.join(root, "work")
    const claude = path.join(root, "bin", "claude")
    try {
      for (const dir of [dataDir, stateDir, configDir, work, path.dirname(claude)]) await mkdir(dir, { recursive: true })
      await ensureAgentsDir(dataDir)
      await copyFile(FAKE!, claude)
      await chmod(claude, 0o755)
      // The user's settings: the backend keeps running between the app's starts, and the fake is its claude.
      await writeFile(
        path.join(configDir, "yukioshi.json"),
        JSON.stringify({ background_agents: { enabled: true, keep_running: true, programs: { claude } } }),
      )
      await ProjectTrust.grant(await ProjectTrust.canonical(work), stateDir)

      const globals = Global.layerWith({
        data: path.join(root, "data"),
        cache: path.join(root, "cache"),
        config: configDir,
        state: stateDir,
        tmp: path.join(root, "tmp"),
        bin: path.join(root, "cache", "bin"),
        log: path.join(root, "data", "log"),
        repos: path.join(root, "data", "repos"),
      })
      const program: Program = { explicit: BACKEND, embedded: null, dataDir }
      const app = (
        withProgram: boolean,
        body: (server: ServerHandle) => Effect.Effect<void, unknown, Scope.Scope>,
      ) =>
        Effect.runPromise(
          Effect.scoped(
            Effect.gen(function* () {
              const server = yield* serveRoutes(
                {
                  password: "secret",
                  app: { name: "test", version: "1.2.3", channel: "test" },
                  database: { path: path.join(root, "yukioshi.db") },
                  models: { fetch: false },
                  fs: { filewatcher: false },
                  config: { directory: work },
                },
                [
                  Global.node.replace(globals),
                ],
              ).pipe(Effect.provideService(Program, withProgram ? program : undefined))
              yield* body(server)
            }),
          ),
        )

      // The TUI side of one app run: the host of the server, the session and the notices the TUI shows.
      const tui = (server: ServerHandle) => {
        const auth = `Basic ${btoa("yukioshi:secret")}`
        const fetchServer = (input: string | URL, init?: RequestInit) => {
          const headers = new Headers(init?.headers)
          headers.set("host", "127.0.0.1:4096")
          headers.set("authorization", auth)
          return server.fetch(input, { ...init, headers })
        }
        const host = serverAgentHost({ url: "http://127.0.0.1:4096" }, work, fetchServer)
        const notices: AgentNotice[] = []
        const unsubscribe = host.events((event) => {
          const notice = noticeOfEvent(event)
          if (notice) notices.push(notice)
        })
        const session = createAgentSession({
          connect,
          dataDir,
          notify: () => {},
          backend: () => host.backend(),
          jobNotices: false,
        })
        const close = async () => {
          unsubscribe()
          await session.close()
        }
        return { host, notices, session, close }
      }
      const titles = (notices: AgentNotice[], title: string) => notices.filter((notice) => notice.title === title).length

      // Phase 1: the app is on. The TUI host starts a job; the second message goes to it; the tool starts another; a
      // job is stopped; a job is left running for the restart.
      let runningJob = ""
      await app(true, (server) =>
        Effect.gen(function* () {
          const view = tui(server)
          const setup = yield* Effect.promise(() => view.host.setup("claude", undefined))
          expect(setup.enabled).toBe(true)
          const client: AgentsClient = yield* Effect.promise(() => view.session.client())
          const spec = (prompt: string) => ({
            client_id: crypto.randomUUID(),
            agent: "claude" as const,
            prompt,
            cwd: work,
            policy: setup.policy,
            limits: { minutes: setup.limits.minutes, turns: setup.limits.turns, cost_usd: setup.limits.costUsd },
            session: "fresh" as const,
          })

          // The server follows the backend's events once the TUI listens: the follower is connected before a job starts,
          // since a job that ends before it is connected would not be reported (a user starts a job long after that).
          yield* Effect.promise(() => wait(1500))
          // Started by the TUI host.
          const first = yield* Effect.promise(() => client.call("job.start", spec("hello")))
          yield* Effect.promise(() => until(() => titles(view.notices, "Agent job idle") >= 1, "the first job to finish"))

          // A second message to the same job.
          yield* Effect.promise(() =>
            client.call("job.send", { job: first.id, text: "again", mode: "queue", policy: setup.policy }),
          )
          yield* Effect.promise(() => until(() => titles(view.notices, "Agent job idle") >= 2, "the second message"))

          // Started by the model's tool: the service of the location, as the tool calls it.
          const ctx = yield* Context.get(server.context, LocationServiceMap.Service).contextEffect(
            Location.Ref.make({ directory: AbsolutePath.make(work) }),
          )
          const service = Context.get(ctx, Service)
          yield* service.start({ prompt: "via the tool", agent: "claude" }, { access: "read_only", rules: [] })
          yield* Effect.promise(() => until(() => titles(view.notices, "Agent job idle") >= 3, "the tool's job"))

          // A job that never ends is stopped by the TUI.
          const hung = yield* Effect.promise(() => client.call("job.start", spec(HANG)))
          yield* Effect.promise(() => client.call("job.stop", { job: hung.id }))
          yield* Effect.promise(() => until(() => titles(view.notices, "Agent job stopped") >= 1, "the stop"))

          // A permission request, raised by the fake in Claude's form. The TUI is told and answers; the fake sees the
          // answer. First an allow, then a deny. The fake writes what it saw to answers.log in the job's folder.
          const askAndAnswer = (command: string, decision: "allow" | "deny", asked: number) =>
            Effect.gen(function* () {
              const started = yield* Effect.promise(() =>
                client.call("job.start", spec(JSON.stringify({ permission: command }))),
              )
              yield* Effect.promise(() =>
                until(() => titles(view.notices, "Agent needs an answer") >= asked, `the question ${asked}`),
              )
              // The backend announces the request before it marks the job waiting, so the job is read with job.wait,
              // which returns once the job needs an answer.
              const [waiting] = yield* Effect.promise(() => client.call("job.wait", { jobs: [started.id], seconds: 20 }))
              expect(waiting!.state).toBe("waiting")
              expect(waiting!.requests.length).toBe(1)
              yield* Effect.promise(() =>
                client.call("job.answer", {
                  job: started.id,
                  request: waiting!.requests[0]!.id,
                  answer: { decision, scope: "once" },
                }),
              )
            })
          yield* askAndAnswer("echo allowed", "allow", 1)
          yield* askAndAnswer("echo denied", "deny", 2)
          yield* Effect.promise(() => until(() => titles(view.notices, "Agent job idle") >= 5, "the answered turns"))
          const seen = yield* Effect.promise(() => readFile(path.join(work, "answers.log"), "utf8"))
          expect(seen).toContain("permission allow")
          expect(seen).toContain("permission deny: The user declined this request.")

          // A job that keeps running: the restart must find it.
          const kept = yield* Effect.promise(() => client.call("job.start", spec(HANG)))
          runningJob = kept.id
          yield* Effect.promise(() => view.close())
        }),
      )

      // Phase 2: the app restarts. The running job is found again and its stop is reported.
      await app(true, (server) =>
        Effect.gen(function* () {
          const view = tui(server)
          const client: AgentsClient = yield* Effect.promise(() => view.session.client())
          // The follower takes the running job up once the listener is in place.
          yield* Effect.promise(() => wait(1500))
          const listed = yield* Effect.promise(() => client.call("job.list", { all: true }))
          expect(listed.some((job) => job.id === runningJob && job.state !== "stopped")).toBe(true)
          yield* Effect.promise(() => client.call("job.stop", { job: runningJob }))
          yield* Effect.promise(() =>
            until(() => view.notices.some((notice) => notice.message.includes(runningJob)), "the restart's stop"),
          )
          yield* Effect.promise(() => view.close())
        }),
      )

      // Phase 3: the backend is off. The app starts, the feature says it is not available, and no job starts.
      await app(false, (server) =>
        Effect.gen(function* () {
          const view = tui(server)
          const setup = yield* Effect.promise(() => view.host.setup("claude", undefined))
          expect(setup.enabled).toBe(false)
          yield* Effect.promise(() => view.close())
        }),
      )
    } finally {
      // Stops the backend this test started: its command line names this test's data folder.
      spawnSync("pkill", ["-f", dataDir])
      await wait(300)
      await rm(root, { recursive: true, force: true })
    }
  },
  120_000,
)
