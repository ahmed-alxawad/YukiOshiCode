export * as Indexing from "./indexing.js"

import { Schema } from "effect"

// The codebase index for semantic code_search: off unless indexing.enabled is set, and read without starting it.
export const Status = Schema.Struct({
  state: Schema.Literals(["disabled", "standby", "indexing", "indexed", "error"]),
  message: Schema.String,
  processedFiles: Schema.Int,
  totalFiles: Schema.Int,
}).annotate({ identifier: "Indexing.Status" })
export interface Status extends Schema.Schema.Type<typeof Status> {}
