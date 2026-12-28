export * as ConfigAgent from "./agent.js"

import { Effect, Schema } from "effect"
import { Permission } from "../permission.js"
import { optional, PositiveInt } from "../schema.js"
import { ConfigHooks } from "./hooks.js"
import { ConfigModel } from "./model.js"
import { ConfigProvider } from "./provider.js"

export const Color = Schema.String.check(Schema.isPattern(/^#[0-9a-fA-F]{6}$/u))
export const Mode = Schema.Literals(["subagent", "primary", "all"])

export class Info extends Schema.Class<Info>("Config.Agent")({
  model: ConfigModel.Selection.pipe(optional),
  request: ConfigProvider.Request.pipe(optional),
  system: Schema.String.pipe(optional),
  description: Schema.String.pipe(optional),
  mode: Mode.pipe(optional),
  hidden: Schema.Boolean.pipe(optional),
  // An unsupported color, such as a V1 theme name, should not drop the whole agent.
  color: Color.pipe(
    Schema.catchDecoding(() => Effect.succeedNone),
    optional,
  ),
  steps: PositiveInt.pipe(optional),
  memory: Schema.Literals(["user", "project"]).pipe(optional).annotate({
    description:
      "Give the agent its own memory, read into its prompt: 'user' is shared by all projects, 'project' lives in the project's .yukioshi/agent-memory folder. Project agent files may not set it until the project is trusted.",
  }),
  skills: Schema.Array(Schema.String).pipe(optional).annotate({
    description:
      "Skills whose instructions are put into the agent's prompt, at most 32. Unknown names are skipped.",
  }),
  disabled: Schema.Boolean.pipe(optional),
  permissions: Permission.Ruleset.pipe(optional),
  hooks: ConfigHooks.AgentInfo.pipe(optional).annotate({
    description:
      "preToolUse, postToolUse and stop hooks for this agent's own sessions. Ignored for agent files of an untrusted project and for Claude agent files.",
  }),
}) {}
