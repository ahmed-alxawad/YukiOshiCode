export * as ConfigRepoMap from "./repo-map.js"

import { Schema } from "effect"
import { optional, PositiveInt } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.RepoMap")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Add a compact map of the repository's key files and definitions to the system context. Off by default; read from the global config only.",
  }),
  tokens: PositiveInt.pipe(optional).annotate({
    description: "Token budget for the repo map (default 1024).",
  }),
}) {}
