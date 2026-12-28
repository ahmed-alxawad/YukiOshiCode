export * as ConfigDelegate from "./delegate.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

/** Default limit of one delegated session: 30 minutes. */
export const DEFAULT_TIMEOUT = 30 * 60 * 1000

export const Agent = Schema.Struct({
  command: Schema.Array(Schema.String).annotate({
    description: "Command and arguments to spawn the external ACP agent process.",
  }),
  env: optional(Schema.Record(Schema.String, Schema.String)).annotate({
    description: "Optional environment variables for the agent process.",
  }),
  timeout: optional(PositiveInt).annotate({
    description: "Timeout in milliseconds for the delegated session. Defaults to 30 minutes (1,800,000 ms).",
  }),
  handshakeTimeout: optional(Schema.Unknown).annotate({
    description:
      "Milliseconds the agent may take to answer each ACP handshake step (initialize and new session). Defaults to 60 seconds (60,000 ms). Raise it for slow first starts such as a first npx download. Values that are not a positive finite number are ignored.",
  }),
})
export type Agent = Schema.Schema.Type<typeof Agent>

export const Info = Schema.Struct({
  enabled: optional(Schema.Boolean).annotate({
    description: "Enable delegating tasks to external coding agents over ACP. Defaults to false.",
  }),
  agents: optional(Schema.Record(Schema.String, Agent)).annotate({
    description: "Configured external agents accessible by the delegate tool.",
  }),
})
export type Info = Schema.Schema.Type<typeof Info>
