export * as ConfigSubagents from "./subagents.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Subagents")({
  background: Schema.Boolean.pipe(optional).annotate({
    description:
      "Allow subagent calls with background: true, which run while the parent keeps working and report back when they go idle. Off by default: subagents are waited for.",
  }),
  parallel: Schema.Boolean.pipe(optional).annotate({
    description:
      "Offer the task_parallel tool, which runs up to 8 subagents together and waits for all of them. Off by default.",
  }),
  fork: Schema.Boolean.pipe(optional).annotate({
    description:
      "Allow subagent calls with fork: true, which start the subagent with a copy of the conversation so far. Off by default.",
  }),
}) {}
