import { describe, expect } from "bun:test"
import { Project } from "@yukioshi/schema/project"
import { Session } from "@yukioshi/schema/session"
import { AbsolutePath } from "@yukioshi/core/schema"
import { ApiUsageReport } from "@yukioshi/core/api-usage-report"
import { Database } from "@yukioshi/core/database/database"
import { CredentialTable } from "@yukioshi/core/credential/sql"
import { Integration } from "@yukioshi/core/integration"
import { Model } from "@yukioshi/core/model"
import { Provider } from "@yukioshi/core/provider"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { SessionMessageTable, SessionTable } from "@yukioshi/core/session/sql"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Effect, Layer } from "effect"
import path from "node:path"
import { socketRoot, tmpdir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import { job } from "./background-agents/stand-in"

const it = testEffect(AppNodeBuilder.build(LayerNode.group([Database.node]), []))
const projectID = Project.ID.make("api-usage-project")
const sessionID = Session.ID.make("ses_api_usage")
const now = Date.now()

/** A stored assistant step; `data` is the JSON the session message keeps. */
let seq = 0
function step(id: string, providerID: string, data: Record<string, unknown>) {
  return {
    id,
    session_id: sessionID,
    type: "assistant" as const,
    seq: seq++,
    time_created: now,
    data: {
      type: "assistant",
      model: { providerID, id: "model-a" },
      tokens: { input: 1000, output: 100, reasoning: 0, cache: { read: 0, write: 0 } },
      time: { created: now, completed: now },
      ...data,
    },
  }
}

/** Stubs for the services the report reads: provider `env-provider` has an env key, nothing else is connected. */
const stubs = Layer.mergeAll(
  Layer.succeed(
    Model.Service,
    Model.Service.of({ get: () => Effect.succeed(undefined) } as unknown as Model.Interface),
  ),
  Layer.succeed(
    Provider.Service,
    Provider.Service.of({ get: () => Effect.succeed(undefined) } as unknown as Provider.Interface),
  ),
  Layer.succeed(
    Integration.Service,
    Integration.Service.of({
      connection: {
        active: (id: Integration.ID) =>
          Effect.succeed(id === "env-provider" ? { type: "env" as const, name: "PROVIDER_KEY" } : undefined),
      },
    } as unknown as Integration.Interface),
  ),
)

describe("ApiUsageReport", () => {
  it.effect("counts stored keys and environment keys as API and leaves plans and unknown steps out", () =>
    Effect.gen(function* () {
      const db = (yield* Database.Service).db
      yield* db
        .insert(ProjectTable)
        .values([{ id: projectID, worktree: AbsolutePath.make("/api-usage"), name: "api-usage", sandboxes: [] }])
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(SessionTable)
        .values([{ id: sessionID, project_id: projectID, slug: "api", directory: "/api-usage", version: "test" }])
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(CredentialTable)
        .values([
          { id: "cred_key" as never, label: "key", value: { type: "key", key: "x" } as never, active: true },
          { id: "cred_plan" as never, label: "plan", value: { type: "oauth", access: "x", refresh: "y", expires: 1, methodID: "browser" } as never, active: true },
        ])
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(SessionMessageTable)
        .values([
          step("msg_stored_key", "some-provider", { credentialID: "cred_key", cost: 0.25 }),
          step("msg_env_key", "env-provider", { cost: 0.5 }),
          step("msg_plan", "some-provider", { credentialID: "cred_plan", cost: 9 }),
          step("msg_unknown", "some-provider", {}),
          step("msg_missing_cred", "some-provider", { credentialID: "cred_gone", cost: 3 }),
        ] as never)
        .run()
        .pipe(Effect.orDie)

      const report = yield* ApiUsageReport.Service.pipe(
        Effect.provide(ApiUsageReport.layer.pipe(Layer.provide(stubs))),
      )
      const summary = yield* report.get()

      expect(summary.today.rows).toBe(2)
      expect(summary.today.cost).toBeCloseTo(0.75)
      expect(summary.today.costSource).toBe("provider")
      expect(summary.skipped).toEqual({ subscription: 1, unknown: 2 })
    }),
  )
})

describe("ApiUsageReport: delegated jobs", () => {
  const apiJob = (id: string, extra: Record<string, unknown> = {}) =>
    job({
      id,
      agent: "codex",
      model: "gpt-5",
      updated: now,
      billing: "api",
      tokens: { input: 10, output: 5, cache_read: 0, cache_write: 0, cost_usd: 0.25 },
      ...extra,
    })

  /** Writes one project and session, and the given steps, then reads the report with the given jobs. */
  const report = (jobs: readonly ReturnType<typeof job>[], withStep: boolean) =>
    Effect.gen(function* () {
      const db = (yield* Database.Service).db
      yield* db
        .insert(ProjectTable)
        .values([{ id: projectID, worktree: AbsolutePath.make("/api-usage"), name: "api-usage", sandboxes: [] }])
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(SessionTable)
        .values([{ id: sessionID, project_id: projectID, slug: "api", directory: "/api-usage", version: "test" }])
        .run()
        .pipe(Effect.orDie)
      if (withStep)
        yield* db
          .insert(SessionMessageTable)
          .values([step("msg_env_key", "env-provider", { cost: 0.5 })] as never)
          .run()
          .pipe(Effect.orDie)
      const service = yield* ApiUsageReport.Service
      return yield* service.get()
    }).pipe(
      Effect.provide(ApiUsageReport.layerWith(Effect.succeed(() => Promise.resolve(jobs))).pipe(Layer.provide(stubs))),
    )

  it.effect("counts each API job once, however many times the list shows it, and leaves the others out", () =>
    report(
      [
        apiJob("j1"),
        apiJob("j1"),
        apiJob("j2", { billing: "subscription" }),
        apiJob("j3", { billing: undefined }),
      ],
      false,
    ).pipe(
      Effect.map((summary) => {
        expect(summary.today.rows).toBe(1)
        expect(summary.today.cost).toBeCloseTo(0.25)
        expect(summary.today.models).toEqual([expect.objectContaining({ providerID: "codex", modelID: "gpt-5" })])
        expect(summary.skipped).toEqual({ subscription: 1, unknown: 1 })
      }),
    ),
  )

  it.effect("adds a job to the session steps and does not count either of them twice", () =>
    report([apiJob("j1")], true).pipe(
      Effect.map((summary) => {
        expect(summary.today.rows).toBe(2)
        expect(summary.today.cost).toBeCloseTo(0.75)
      }),
    ),
  )

  it.effect("reads no jobs when no agent backend runs: the steps alone are shown", () =>
    Effect.gen(function* () {
      const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-api-usage-", socketRoot())))
      // A program that would start a backend if it were allowed to: the read must not start it.
      const read = ApiUsageReport.readRunningJobs({ explicit: path.join(tmp.path, "missing-agentd"), embedded: null, dataDir: tmp.path })
      expect(yield* Effect.promise(() => read())).toEqual([])
      expect(yield* Effect.promise(() => ApiUsageReport.readRunningJobs(undefined)())).toEqual([])
    }),
  )
})
