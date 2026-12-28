export * as ConfigMemory from "./memory.js"

import { Schema } from "effect"
import { optional, PositiveInt } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Memory")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Enable the memory_save and memory_recall tools, so the agent can save and recall durable project facts, environment notes and corrections across sessions. Off by default.",
  }),
  max_chars: PositiveInt.pipe(optional).annotate({
    description:
      "Most characters a project's memory may hold across all its entries (default 4000). Memory is shown to the agent at the start of every request, so when it is full the agent must merge or forget entries before saving more.",
  }),
}) {}
