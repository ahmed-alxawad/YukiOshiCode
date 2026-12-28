export * as ConfigCodeGraph from "./code-graph.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.CodeGraph")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description: "Enable the read-only code_graph tool. Off by default.",
  }),
  graphPath: Schema.String.pipe(optional).annotate({
    description: "Workspace-relative Graphify graph file path. Defaults to graphify-out/graph.json.",
  }),
  command: Schema.String.pipe(optional).annotate({
    description: "Optional Graphify executable used when refreshing the graph.",
  }),
  args: Schema.String.pipe(Schema.Array, optional).annotate({
    description: "Arguments passed to the Graphify executable when refreshing.",
  }),
  timeoutMs: PositiveInt.pipe(optional).annotate({
    description: "Maximum time allowed for a Graphify refresh.",
  }),
  maxGraphBytes: PositiveInt.pipe(optional).annotate({
    description: "Maximum Graphify graph file size accepted by the loader.",
  }),
}) {}
