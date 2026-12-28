export * as ConfigTriggers from "./triggers.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Triggers")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Accept unattended runs at POST /trigger. Off by default; read from the global config only, so a project cannot enable it.",
  }),
  token_env: Schema.String.pipe(optional).annotate({
    description:
      "Name of the environment variable that holds the bearer token for POST /trigger. The token must be at least 32 characters.",
  }),
  directories: Schema.Array(Schema.String).pipe(optional).annotate({
    description: "Directories a trigger may run in. A request for any other directory is refused.",
  }),
  mode: Schema.Literals(["review", "plan"]).pipe(optional).annotate({
    description:
      "Permission mode of triggered runs: review lets only read-only actions run, plan lets only read-only actions run and denies the rest. Defaults to review.",
  }),
}) {}
