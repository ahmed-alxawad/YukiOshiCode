export * as ConfigRedact from "./redact.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Redact")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Mask unmistakable secrets in log lines and in the audit log (defaults to true). Read from the global config only.",
  }),
  patterns: Schema.mutable(Schema.Array(Schema.String)).pipe(optional).annotate({
    description: "Extra regex patterns to redact.",
  }),
  allow: Schema.mutable(Schema.Array(Schema.String)).pipe(optional).annotate({
    description: "Specific secret values to never mask.",
  }),
}) {}
