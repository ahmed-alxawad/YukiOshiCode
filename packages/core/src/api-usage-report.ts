export * as ApiUsageReport from "./api-usage-report.js"

import { AgentsError, type AgentsClient } from "@yukioshi/agents"
import type { JobInfo } from "@yukioshi/agents/types"
import { Model as ModelSchema } from "@yukioshi/schema/model"
import { Provider as ProviderSchema } from "@yukioshi/schema/provider"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Clock, Context, Effect, Layer } from "effect"
import { sql } from "drizzle-orm"
import { jobRow, summarize, startOfMonth, stepBilling, type ApiSummary, type Billing, type Price, type StepEvidence, type UsageRow } from "./api-usage.js"
import { openRunningBackend, Program, type Program as ProgramSettings } from "./background-agents/backend.js"
import { jobPages } from "./background-agents/list.js"
import { CredentialTable } from "./credential/sql.js"
import { Database } from "./database/database.js"
import { Integration } from "./integration.js"
import { Model } from "./model.js"
import { Provider } from "./provider.js"
import { SessionMessageTable, SessionTable } from "./session/sql.js"

export interface Interface {
  /** API-billed spend of this month, this week and today, from the stored assistant steps. */
  readonly get: () => Effect.Effect<ApiSummary>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/ApiUsageReport") {}

/** The delegated jobs of the agent backend, as its job list has them (every page, every project). */
export type JobReader = () => Promise<readonly JobInfo[]>

/**
 * Reads the jobs of the agent backend that is already running. It never starts one: with none running there are no
 * jobs to count. Any other failure is thrown to the caller.
 */
export function readRunningJobs(program: ProgramSettings | undefined): JobReader {
  return async () => {
    if (program === undefined) return []
    let client: AgentsClient
    try {
      client = await openRunningBackend(program)
    } catch (error) {
      if (error instanceof AgentsError && error.code === "not_running") return []
      throw error
    }
    try {
      const jobs: JobInfo[] = []
      for await (const page of jobPages(client, true)) jobs.push(...page)
      return jobs
    } finally {
      await client.close()
    }
  }
}

type StepRow = {
  id: string
  timeCreated: number
  providerID: string | null
  modelID: string | null
  credentialID: string | null
  completed: number | null
  input: number | null
  output: number | null
  reasoning: number | null
  cacheRead: number | null
  cacheWrite: number | null
  cost: number | null
}

/**
 * Reads the assistant steps of this month. Each step's billing comes from the stored credential it recorded; a step
 * with no recorded credential is judged from the provider's active connection and settings now (see `stepBilling`).
 * That reading is the connection at query time, so a sign-in changed after a step can mislabel it.
 */
/**
 * The API spend of the stored steps and of the delegated jobs. A job is counted once by its id (`job:` rows never
 * share an id with a step), and only when the program reported it as API billed (see `summarize`).
 */
export const layerWith = (jobs: Effect.Effect<JobReader>) =>
  Layer.effect(
    Service,
    Effect.gen(function* () {
      const db = (yield* Database.Service).db
      const catalog = yield* Model.Service
      const providers = yield* Provider.Service
      const integrations = yield* Integration.Service
      const readJobs = yield* jobs

      const get = Effect.fn("ApiUsageReport.get")(function* () {
        const now = yield* Clock.currentTimeMillis
        const since = startOfMonth(now)
        const steps = yield* db
          .all<StepRow>(
            sql`
            SELECT
              message.id AS id,
              message.time_created AS timeCreated,
              json_extract(message.data, '$.model.providerID') AS providerID,
              json_extract(message.data, '$.model.id') AS modelID,
              json_extract(message.data, '$.credentialID') AS credentialID,
              json_extract(message.data, '$.time.completed') AS completed,
              json_extract(message.data, '$.tokens.input') AS input,
              json_extract(message.data, '$.tokens.output') AS output,
              json_extract(message.data, '$.tokens.reasoning') AS reasoning,
              json_extract(message.data, '$.tokens.cache.read') AS cacheRead,
              json_extract(message.data, '$.tokens.cache.write') AS cacheWrite,
              json_extract(message.data, '$.cost') AS cost
            FROM ${SessionMessageTable} AS message
            JOIN ${SessionTable} AS session ON session.id = message.session_id
            WHERE message.type = 'assistant'
              AND message.time_created >= ${since}
              AND (session.fork_session_id IS NULL OR message.time_created >= session.time_created)
          `,
          )
          .pipe(Effect.orDie)
        const credentials = new Map(
          (yield* db
            .all<{ id: string; type: string | null }>(sql`SELECT id, json_extract(value, '$.type') AS type FROM ${CredentialTable}`)
            .pipe(Effect.orDie)).map((row) => [row.id, row.type]),
        )

        const providerIDs = [...new Set(steps.map((step) => step.providerID).filter((id): id is string => id !== null))]
        const connections = new Map<string, { connection: "env" | "credential" | undefined; configuredKey: boolean }>()
        for (const providerID of providerIDs) {
          const provider = yield* providers.get(ProviderSchema.ID.make(providerID))
          const connection = yield* integrations.connection.active(
            Integration.ID.make(provider?.integrationID ?? providerID),
          )
          const key = (provider?.settings as Record<string, unknown> | undefined)?.apiKey
          connections.set(providerID, {
            connection: connection?.type === "env" || connection?.type === "credential" ? connection.type : undefined,
            configuredKey: typeof key === "string" && key !== "",
          })
        }

        const prices = new Map<string, Price | undefined>()
        for (const step of steps) {
          if (step.providerID === null || step.modelID === null) continue
          const key = `${step.providerID}\u0000${step.modelID}`
          if (prices.has(key)) continue
          const model = yield* catalog.get(ProviderSchema.ID.make(step.providerID), ModelSchema.ID.make(step.modelID))
          const tier = model?.cost.find((cost) => cost.tier === undefined) ?? model?.cost[0]
          prices.set(
            key,
            tier && { input: tier.input, output: tier.output, cacheRead: tier.cache.read, cacheWrite: tier.cache.write },
          )
        }

        // A backend that cannot be read now leaves its jobs out: the step rows are still shown, and the failure is logged.
        const delegated = yield* Effect.promise(() => readJobs()).pipe(
          Effect.catch((error) => Effect.logWarning("api usage: the agent backend's jobs could not be read", { error }).pipe(Effect.as([]))),
        )
        const rows: UsageRow[] = steps.map((step) => {
          const providerID = step.providerID ?? "unknown"
          const known = connections.get(providerID) ?? { connection: undefined, configuredKey: false }
          const stored = step.credentialID === null ? undefined : credentials.get(step.credentialID)
          const billing: Billing =
            step.credentialID !== null && stored === undefined
              ? "unknown" // the stored credential is gone: its type can no longer be read
              : stepBilling({
                  credential: stored === "key" || stored === "oauth" || stored === "external" ? stored : undefined,
                  connection: known.connection,
                  configuredKey: known.configuredKey,
                } satisfies StepEvidence)
          return {
            id: step.id,
            time: step.completed ?? step.timeCreated,
            providerID,
            modelID: step.modelID,
            billing,
            tokens: {
              input: step.input ?? 0,
              output: step.output ?? 0,
              reasoning: step.reasoning ?? 0,
              cacheRead: step.cacheRead ?? 0,
              cacheWrite: step.cacheWrite ?? 0,
            },
            reportedCost: step.cost,
          }
        })

        rows.push(...delegated.map(jobRow))

        return summarize(rows, now, (providerID, modelID) =>
          modelID === null ? undefined : prices.get(`${providerID}\u0000${modelID}`),
        )
      })

      return Service.of({ get })
    }),
  )

export const layer = layerWith(Effect.gen(function* () {
  return readRunningJobs(yield* Program)
}))

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Database.node, Model.node, Provider.node, Integration.node],
})
