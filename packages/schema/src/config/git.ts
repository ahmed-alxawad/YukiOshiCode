export * as ConfigGit from "./git.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Git")({
  auto_commit: Schema.Boolean.pipe(optional).annotate({
    description:
      "Commit each completed turn's changes (only the files that turn changed). `yukioshi undo` drops only these unpushed commits. Off by default.",
  }),
}) {}
