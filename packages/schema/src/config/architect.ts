export * as ConfigArchitect from "./architect.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

const ModelString = Schema.String.check(
  Schema.isPattern(/^[^/\s]+\/\S+$/, { message: 'must look like "provider/model", for example "anthropic/claude-sonnet-4-5"' }),
)

export class Info extends Schema.Class<Info>("Config.Architect")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Architect/editor mode: a read-only planner model writes an edit plan, then an editor subagent with its own model applies it. Off by default.",
  }),
  planner_model: ModelString.pipe(optional).annotate({
    description: "Model of the planner (provider/model). Defaults to the session model.",
  }),
  editor_model: ModelString.pipe(optional).annotate({
    description: "Model of the editor subagent (provider/model). Defaults to the planner's model.",
  }),
}) {}
