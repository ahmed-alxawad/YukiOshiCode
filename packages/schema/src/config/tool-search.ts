export * as ConfigToolSearch from "./tool-search.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

/** Characters of MCP tool definitions above which "auto" sends them by name only. */
export const DEFAULT_THRESHOLD = 20_000

export class Info extends Schema.Class<Info>("Config.ToolSearch")({
  enabled: Schema.Union([Schema.Boolean, Schema.Literal("auto")]).pipe(optional).annotate({
    description:
      'How MCP tools reach the model. "auto" sends them by name only, found with `search` in Code Mode, when their definitions exceed `threshold` characters; true always does that; false always sends every MCP tool directly. Defaults to "auto".',
  }),
  threshold: PositiveInt.pipe(optional).annotate({
    description: 'Characters of MCP tool definitions above which "auto" sends them by name only. Defaults to 20000.',
  }),
}) {}
