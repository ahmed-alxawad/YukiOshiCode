export * as ConfigToolLimits from "./tool-limits.js"

import { Schema } from "effect"
import { NonNegativeInt, optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.ToolLimits")({
  repeat_nudge: Schema.Boolean.pipe(optional).annotate({
    description:
      "Add a note to a tool result when the model repeats the same call with the same input and gets the same result (from the third time in a turn). On by default.",
  }),
  timeout: Schema.Union([NonNegativeInt, Schema.Record(Schema.String, NonNegativeInt)])
    .pipe(optional)
    .annotate({
      description:
        'Time limit for tool calls in milliseconds: one number for all tools, or per tool ({ "*": 120000, "webfetch": 30000 }). 0 turns a limit off. A catch-all limit skips shell, subagent and question, which have their own. No limit by default.',
    }),
}) {}
