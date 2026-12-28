export * as ConfigGoal from "./goal.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Goal")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Allow /goal: keep working on a standing objective, checked by a small model after every turn, until it is done. On by default; nothing happens until you set a goal.",
  }),
  max_rounds: PositiveInt.pipe(optional).annotate({
    description: "How many automatic continuation rounds a goal may run before it pauses for you. Default 20.",
  }),
}) {}
