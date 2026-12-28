// Spend of API-billed usage only: YukiOshi's own sessions and delegated jobs, each counted once.
// Pure: no I/O, no clock reads (the caller passes `now`). Subscription logins are never counted here.

export type Billing = "api" | "subscription" | "unknown"

/** One piece of usage, from a session step or a delegated job. `id` is unique across both kinds. */
export type UsageRow = {
  id: string
  /** When the usage counts, in milliseconds: a step's completion, a job's last update. */
  time: number
  providerID: string
  modelID: string | null
  billing: Billing
  tokens: { input: number; output: number; reasoning: number; cacheRead: number; cacheWrite: number }
  /** The cost the program reported in USD. Absent or null when it reported none. A reported zero is authoritative. */
  reportedCost?: number | null
}

/** Catalog price in USD per one million tokens, untiered. */
export type Price = { input: number; output: number; cacheRead: number; cacheWrite: number }

/** `provider`: reported by the program. `estimate`: computed from the model catalog. `unknown`: no cost and no price. */
export type CostSource = "provider" | "estimate" | "unknown"

export type Bucket = {
  rows: number
  input: number
  /** Visible output plus reasoning tokens. */
  output: number
  cacheRead: number
  /** USD. `null` when a row has neither a reported cost nor a catalog price: an unknown price is never shown as 0. */
  cost: number | null
  costSource: CostSource
}

export type ModelBucket = Bucket & { providerID: string; modelID: string | null }
export type Period = Bucket & { models: ModelBucket[] }
export type ApiSummary = {
  today: Period
  week: Period
  month: Period
  /** Rows left out because they are not API-billed, over all rows given. */
  skipped: { subscription: number; unknown: number }
}

export function startOfDay(now: number) {
  const date = new Date(now)
  date.setHours(0, 0, 0, 0)
  return date.getTime()
}

/** Monday 00:00 local time. */
export function startOfWeek(now: number) {
  const date = new Date(now)
  date.setHours(0, 0, 0, 0)
  date.setDate(date.getDate() - ((date.getDay() + 6) % 7))
  return date.getTime()
}

export function startOfMonth(now: number) {
  const date = new Date(now)
  date.setDate(1)
  date.setHours(0, 0, 0, 0)
  return date.getTime()
}

/** Maps a stored credential type to how its usage is paid. Only a stored API key counts as API. */
export function billingOf(type: "key" | "oauth" | "external" | undefined): Billing {
  if (type === "key") return "api"
  if (type === "oauth") return "subscription"
  return "unknown"
}

/** A delegated job as the agents backend reports it. Structural, so the core package needs no agents import. */
export type JobLike = {
  id: string
  agent: string
  model: string | null
  updated: number
  billing?: Billing
  tokens: { input: number; output: number; cache_read: number; cache_write: number; cost_usd: number | null }
}

export function jobRow(job: JobLike): UsageRow {
  return {
    id: `job:${job.id}`,
    time: job.updated,
    providerID: job.agent,
    modelID: job.model,
    billing: job.billing ?? "unknown",
    tokens: {
      input: job.tokens.input,
      output: job.tokens.output,
      reasoning: 0,
      cacheRead: job.tokens.cache_read,
      cacheWrite: job.tokens.cache_write,
    },
    reportedCost: job.tokens.cost_usd,
  }
}

/** The USD cost of a row: what the program reported, else the catalog price, else undefined. */
export function costOf(row: UsageRow, price: Price | undefined): { usd: number; source: "provider" | "estimate" } | undefined {
  if (row.reportedCost !== undefined && row.reportedCost !== null) return { usd: row.reportedCost, source: "provider" }
  if (!price) return undefined
  const t = row.tokens
  const usd =
    (t.input * price.input +
      (t.output + t.reasoning) * price.output +
      t.cacheRead * price.cacheRead +
      t.cacheWrite * price.cacheWrite) /
    1_000_000
  return { usd, source: "estimate" }
}

type Acc = {
  rows: number
  input: number
  output: number
  cacheRead: number
  usd: number
  unknown: number
  estimate: number
}

const empty = (): Acc => ({ rows: 0, input: 0, output: 0, cacheRead: 0, usd: 0, unknown: 0, estimate: 0 })

function finish(acc: Acc): Bucket {
  const costSource: CostSource = acc.unknown > 0 ? "unknown" : acc.estimate > 0 ? "estimate" : "provider"
  return {
    rows: acc.rows,
    input: acc.input,
    output: acc.output,
    cacheRead: acc.cacheRead,
    cost: acc.unknown > 0 ? null : acc.usd,
    costSource,
  }
}

function add(acc: Acc, row: UsageRow, price: Price | undefined): Acc {
  const priced = costOf(row, price)
  return {
    rows: acc.rows + 1,
    input: acc.input + row.tokens.input,
    output: acc.output + row.tokens.output + row.tokens.reasoning,
    cacheRead: acc.cacheRead + row.tokens.cacheRead,
    usd: acc.usd + (priced?.usd ?? 0),
    unknown: acc.unknown + (priced ? 0 : 1),
    estimate: acc.estimate + (priced?.source === "estimate" ? 1 : 0),
  }
}

function period(rows: readonly UsageRow[], since: number, price: (row: UsageRow) => Price | undefined): Period {
  let total = empty()
  const models = new Map<string, { key: { providerID: string; modelID: string | null }; acc: Acc }>()
  for (const row of rows) {
    if (row.time < since) continue
    const p = price(row)
    const key = `${row.providerID}\u0000${row.modelID ?? ""}`
    const model = models.get(key) ?? { key: { providerID: row.providerID, modelID: row.modelID }, acc: empty() }
    model.acc = add(model.acc, row, p)
    models.set(key, model)
    total = add(total, row, p)
  }
  const list: ModelBucket[] = [...models.values()].map(({ key, acc }) => ({ ...key, ...finish(acc) }))
  list.sort((a, b) => {
    if (a.cost === null && b.cost !== null) return 1
    if (b.cost === null && a.cost !== null) return -1
    return (b.cost ?? 0) - (a.cost ?? 0) || a.providerID.localeCompare(b.providerID) || (a.modelID ?? "").localeCompare(b.modelID ?? "")
  })
  return { ...finish(total), models: list }
}

/**
 * Today, this week and this month of API-billed usage. A row whose id was already seen is ignored, so a job that
 * shows up twice counts once. `priceOf` gives the catalog price for a provider and model, when it has one.
 */
export function summarize(
  rows: readonly UsageRow[],
  now: number,
  priceOf: (providerID: string, modelID: string | null) => Price | undefined,
): ApiSummary {
  const seen = new Set<string>()
  const skipped = { subscription: 0, unknown: 0 }
  const api: UsageRow[] = []
  for (const row of rows) {
    if (seen.has(row.id)) continue
    seen.add(row.id)
    if (row.billing === "subscription") skipped.subscription++
    else if (row.billing === "unknown") skipped.unknown++
    else api.push(row)
  }
  const price = (row: UsageRow) => priceOf(row.providerID, row.modelID)
  return {
    today: period(api, startOfDay(now), price),
    week: period(api, startOfWeek(now), price),
    month: period(api, startOfMonth(now), price),
    skipped,
  }
}

/** `$0.84`, `<$0.01` for a small positive amount, `unknown` for no price. */
export function formatUsd(value: number | null): string {
  if (value === null) return "unknown"
  if (value > 0 && value < 0.01) return "<$0.01"
  return `$${value.toFixed(2)}`
}

/**
 * What the provider's credential evidence says about one step. `credential` is the stored credential that served the
 * step (its type), when the step recorded one. `connection` is the provider's active connection now: `env` when an
 * environment key is the connection. `configuredKey` is true when the provider's settings carry an `apiKey`.
 */
export type StepEvidence = {
  credential?: "key" | "oauth" | "external" | undefined
  connection?: "env" | "credential" | undefined
  configuredKey: boolean
}

/**
 * Billing of one step. A stored key is API, a stored sign-in is a plan (subscription). A step that recorded no stored
 * credential used an environment key or a configured key when one is there; anything else (an identity token, no
 * key at all) is unknown and is never guessed.
 */
export function stepBilling(evidence: StepEvidence): Billing {
  if (evidence.credential !== undefined) return billingOf(evidence.credential)
  if (evidence.connection === "env" || evidence.configuredKey) return "api"
  return "unknown"
}
