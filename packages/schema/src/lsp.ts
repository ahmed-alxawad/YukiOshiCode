export * as Lsp from "./lsp.js"

import { Schema } from "effect"
import { optional } from "./schema.js"

// One language server the project uses: connected, or unavailable with the reason it did not start.
export const Status = Schema.Struct({
  id: Schema.String,
  root: Schema.String,
  status: Schema.Literals(["connected", "unavailable"]),
  message: optional(Schema.String),
}).annotate({ identifier: "Lsp.Status" })
export interface Status extends Schema.Schema.Type<typeof Status> {}
