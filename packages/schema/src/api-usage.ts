export * as ApiUsage from "./api-usage.js"

import { Schema } from "effect"

/** Mirrors `core/src/api-usage.ts`: API-billed spend only, each step or job counted once. */
export const CostSource = Schema.Literals(["provider", "estimate", "unknown"]).annotate({
  identifier: "ApiUsage.CostSource",
})
export type CostSource = typeof CostSource.Type

export const Bucket = Schema.Struct({
  rows: Schema.Int,
  input: Schema.Finite,
  /** Visible output plus reasoning tokens. */
  output: Schema.Finite,
  cacheRead: Schema.Finite,
  /** USD. `null` when a row has neither a reported cost nor a catalog price. */
  cost: Schema.NullOr(Schema.Finite),
  costSource: CostSource,
}).annotate({ identifier: "ApiUsage.Bucket" })

export const ModelBucket = Schema.Struct({
  ...Bucket.fields,
  providerID: Schema.String,
  modelID: Schema.NullOr(Schema.String),
}).annotate({ identifier: "ApiUsage.ModelBucket" })

export const Period = Schema.Struct({
  ...Bucket.fields,
  models: Schema.Array(ModelBucket),
}).annotate({ identifier: "ApiUsage.Period" })

export const Summary = Schema.Struct({
  today: Period,
  week: Period,
  month: Period,
  /** Rows left out because they are not API-billed. */
  skipped: Schema.Struct({ subscription: Schema.Int, unknown: Schema.Int }),
}).annotate({ identifier: "ApiUsage.Summary" })
export interface Summary extends Schema.Schema.Type<typeof Summary> {}
