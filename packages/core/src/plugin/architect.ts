export * as ArchitectPlugin from "./architect.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Agent } from "@yukioshi/schema/agent"
import { Model } from "@yukioshi/schema/model"
import { Effect } from "effect"
import { Config } from "../config.js"

export const PLANNER = Agent.ID.make("architect")
export const EDITOR = Agent.ID.make("architect-editor")

const PLANNER_PROMPT = [
  "You are the architect in a two-model workflow. You can only read the project: you cannot edit files or run commands.",
  "Investigate what is needed, then write a concrete edit plan: for every file, the exact change (what to add, replace or remove, with the key lines).",
  `Then call the subagent tool ONCE with agent "${EDITOR}" and the complete plan as its prompt. The editor sees only that prompt, so include everything it needs.`,
  "The editor reports back in the background. When its result arrives, answer the user with a short summary of what the editor did, and mention anything that failed.",
].join("\n")

const EDITOR_PROMPT = [
  "You are the editor in a two-model workflow. The prompt is an edit plan written by the architect. Apply it exactly with your edit tools.",
  "Do not redesign the plan. If a step cannot be applied, say which one and why. Finish with a short list of the files you changed.",
].join("\n")

export interface Settings {
  readonly plannerModel?: Model.Ref
  readonly editorModel?: Model.Ref
  /** Makes the planner the default agent. Set only when the user's config names no default agent. */
  readonly defaultPlanner?: boolean
}

/**
 * Architect/editor mode. Not registered unless the user turns it on: the planner can only read, and it hands its plan
 * to the editor subagent through the normal subagent path, so the parent's deny rules still apply to the editor.
 */
export function make(settings: Settings) {
  return define({
    id: "yukioshi.architect",
    effect: Effect.fn(function* (ctx) {
      yield* ctx.agent.transform((editor) => {
        if (settings.defaultPlanner) editor.default(PLANNER)
        editor.update(PLANNER, (item) => {
          item.name = Agent.Name.make("Architect")
          item.description = "Architect mode: a read-only planner that hands a plan to an editor subagent."
          item.mode = "primary"
          item.system = PLANNER_PROMPT
          item.model = settings.plannerModel
          item.permissions.push(
            { action: "*", resource: "*", effect: "deny" },
            { action: "read", resource: "*", effect: "allow" },
            { action: "read", resource: "*.env", effect: "ask" },
            { action: "read", resource: "*.env.*", effect: "ask" },
            { action: "read", resource: "*.env.example", effect: "allow" },
            { action: "grep", resource: "*", effect: "allow" },
            { action: "glob", resource: "*", effect: "allow" },
            { action: "subagent", resource: "*", effect: "deny" },
            { action: "subagent", resource: EDITOR, effect: "allow" },
          )
        })

        editor.update(EDITOR, (item) => {
          item.name = Agent.Name.make("Architect editor")
          item.description = "Applies an edit plan written by the architect."
          item.mode = "subagent"
          item.hidden = true
          item.system = EDITOR_PROMPT
          item.model = settings.editorModel
        })
      })
    }),
  })
}

/**
 * Registers architect mode from the config's `architect` section. Runs after the config agent plugin, so an explicit
 * `default_agent` still wins. The config layer drops `architect` from project files, so only the user's own config
 * (global, managed, or the command line) can turn it on.
 */
export const Plugin = define({
  id: "yukioshi.architect.config",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const entries = yield* config.entries()
    const settings = Config.latest(entries, "architect")
    if (!settings?.enabled) return
    const plannerModel = settings.planner_model === undefined ? undefined : Model.Ref.parse(settings.planner_model)
    const editorModel = settings.editor_model === undefined ? undefined : Model.Ref.parse(settings.editor_model)
    const defaultPlanner = Config.latest(entries, "default_agent") === undefined
    yield* make({ plannerModel, editorModel, defaultPlanner }).effect(ctx)
  }),
})
