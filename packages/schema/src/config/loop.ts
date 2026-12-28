export * as ConfigLoop from "./loop.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Loop")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Allow /loop, which runs a prompt or slash command again on an interval. On by default; set false to turn it off.",
  }),
  max_runs: PositiveInt.pipe(optional).annotate({
    description: "Most runs of one loop before it stops by itself (default 50). Only the user's own config can change it.",
  }),
  min_interval: PositiveInt.pipe(optional).annotate({
    description:
      "Shortest allowed interval between runs, in seconds (default 60). Only the user's own config can change it.",
  }),
}) {}
