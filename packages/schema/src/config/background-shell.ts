export * as ConfigBackgroundShell from "./background-shell.js"

import { Schema } from "effect"
import { NonNegativeInt, PositiveInt, optional } from "../schema.js"

// The monitor, job_list and job_stop tools and the limits of shell commands that run in the background.
// Read from the global config only in a project's untrusted files: a project cannot turn it on.
export class Info extends Schema.Class<Info>("Config.BackgroundShell")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Give the agent the monitor, job_list and job_stop tools, and apply the limits below to background shell commands. Off by default; the background_shell flag also turns it on.",
  }),
  max_jobs: PositiveInt.pipe(optional).annotate({
    description: "How many background shell commands one session may run at once (default 4).",
  }),
  max_minutes: PositiveInt.pipe(optional).annotate({
    description: "How long a background shell command may run before it is stopped, in minutes (default 30).",
  }),
  run_wait_seconds: NonNegativeInt.pipe(optional).annotate({
    description:
      "When a one-off run ends with background shell commands still running, how many seconds to wait for them before they are stopped (default 60).",
  }),
}) {}
