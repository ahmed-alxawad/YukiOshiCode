export * as ConfigLearning from "./learning.js"

import { Schema } from "effect"
import { optional, PositiveInt } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Learning")({
  skills: Schema.Union([
    Schema.Boolean,
    Schema.Struct({
      enabled: Schema.Boolean.pipe(optional),
      max: PositiveInt.pipe(optional),
      stale_days: PositiveInt.pipe(optional),
    }),
  ]).pipe(optional).annotate({
    description:
      "Let the agent save procedures as learned skills with skill_save (true, or { enabled, max, stale_days }). Read from the global config only. Off by default.",
  }),
  nudges: Schema.Boolean.pipe(optional).annotate({
    description:
      "After a long turn or one that fixed an error, remind the agent once in the next turn that it may save a lesson. Off by default.",
  }),
  min_tool_calls: PositiveInt.pipe(optional).annotate({
    description: "Tool calls in a turn that make it count as long for nudges (default 8).",
  }),
  every_turns: PositiveInt.pipe(optional).annotate({
    description: "Turns to wait between two nudges (default 20).",
  }),
}) {}
