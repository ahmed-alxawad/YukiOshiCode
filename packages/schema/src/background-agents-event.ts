export * as BackgroundAgentsEvent from "./background-agents-event.js"

import { Schema } from "effect"
import { ephemeral } from "./event.js"

// A background job changed. It travels on the server's one event stream, so the TUI subscribes with the type filter.
// Only what the TUI shows: the job's info and, when it ends, its result. The backend's own secret never goes here.
export const Job = ephemeral({
  type: "background-agents.job",
  schema: {
    kind: Schema.Literals(["job.state", "job.finished", "job.notice"]),
    job: Schema.String,
    info: Schema.Unknown,
    result: Schema.optional(Schema.Unknown),
    // A warning of the backend about the job (a host the sandbox refused, for one): its level and its text.
    notice: Schema.optional(Schema.Unknown),
  },
})

export const Definitions = [Job] as const
