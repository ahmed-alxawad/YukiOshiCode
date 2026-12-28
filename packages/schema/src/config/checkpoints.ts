export * as ConfigCheckpoints from "./checkpoints.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Checkpoints")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description: "Create durable git checkpoints after changed turns. Off by default.",
  }),
}) {}
