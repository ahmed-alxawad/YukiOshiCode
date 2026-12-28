export * as ConfigAudit from "./audit.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Audit")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Write a local audit log of tool calls and permission prompts to the state folder, with secrets masked. Off by default; read from the global config only, so a project cannot switch it on or off.",
  }),
}) {}
