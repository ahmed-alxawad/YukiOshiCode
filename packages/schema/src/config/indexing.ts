export * as ConfigIndexing from "./indexing.js"

import { Schema } from "effect"

// Not a full mirror of @yukioshi/code-search's schema: that package validates the object at the point of use.
export const Info = Schema.Record(Schema.String, Schema.Unknown).annotate({
  description:
    "Semantic code search configuration (embedding provider, vector store, model). Validated by @yukioshi/code-search's own schema.",
})
export type Info = Schema.Schema.Type<typeof Info>
