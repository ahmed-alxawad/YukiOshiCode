export * as ConfigAgentsV1 from "./agents"

import { Schema } from "effect"

export const Limits = Schema.Struct({
  max_running: Schema.optional(Schema.Number).annotate({
    description: "Jobs that run at the same time. The rest wait in the queue. Defaults to 8.",
  }),
  minutes: Schema.optional(Schema.Number).annotate({
    description: "Default time limit for one job, in minutes. Defaults to 60.",
  }),
  turns: Schema.optional(Schema.Number).annotate({
    description: "Default turn limit for one job. Defaults to 50.",
  }),
  cost_usd: Schema.optional(Schema.Number).annotate({
    description: "Default cost limit for one job, in US dollars. No limit by default.",
  }),
})

export const Info = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean).annotate({
    description: "Let the agents command and the agents tool start other coding agents. On by default.",
  }),
  reserve_percent: Schema.optional(Schema.Number).annotate({
    description: "Quota kept back for the user, in percent of each agent's limit. Defaults to 10.",
  }),
  keep_running: Schema.optional(Schema.Boolean).annotate({
    description: "Keep the agent backend running in the background as a user service. Off by default.",
  }),
  limits: Schema.optional(Limits).annotate({
    description: "Limits for jobs: how many run at once and the default limits of one job.",
  }),
  programs: Schema.optional(Schema.Record(Schema.String, Schema.String)).annotate({
    description:
      "Program to run for each agent: claude, codex, antigravity or opencode. Looked up in PATH unless it is a full path.",
  }),
}).annotate({
  identifier: "AgentsConfig",
  description: "Coding agents that YukiOshi Code can start, message and stop in the background.",
})

export type Info = Schema.Schema.Type<typeof Info>
