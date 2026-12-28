export * as ModePlugin from "./mode.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Agent } from "@yukioshi/schema/agent"
import { Effect, Types } from "effect"
import * as Mode from "../agent/mode.js"
import GOAL from "../session/prompt/goal.txt"
import REASONING from "../session/prompt/reasoning.txt"
import RESEARCH from "../session/prompt/research.txt"
import ROUTER from "../agent/prompt/mode-router.txt"

const READ_ONLY_SHELL = ["git clean*", "git checkout -- *", "git checkout .", "git reset --hard*", "git restore*", "git stash*", "rm *"]

const modeID = (id: string) => Agent.ID.make(id)

// Reasoning and research answer without changing the project, so edits are denied and only the shell
// commands that cannot throw away work stay open. The last matching rule wins, so these come after the defaults.
function readOnly(item: Types.DeepMutable<Agent.Info>) {
  item.permissions.push({ action: "edit", resource: "*", effect: "deny" })
  item.permissions.push({ action: "delegate", resource: "*", effect: "deny" })
  item.permissions.push({ action: "code_graph", resource: "refresh", effect: "deny" })
  item.permissions.push({ action: "subagent", resource: "general", effect: "deny" })
  for (const command of READ_ONLY_SHELL) item.permissions.push({ action: "shell", resource: command, effect: "deny" })
}

export const Plugin = define({
  id: "opencode.mode",
  effect: Effect.fn(function* (ctx) {
    yield* ctx.agent.transform((editor) => {
      editor.update(modeID("goal"), (item) => {
        item.name = Agent.Name.make("Goal")
        item.description = "Goal mode. Works toward a stated goal autonomously, step by step, until it is done and verified."
        item.mode = "primary"
        item.instructions = GOAL
      })

      editor.update(modeID("reasoning"), (item) => {
        item.name = Agent.Name.make("Reasoning")
        item.description = "Reasoning mode. Thinks problems through carefully and answers without making changes."
        item.mode = "primary"
        item.instructions = REASONING
        readOnly(item)
      })

      editor.update(modeID("research"), (item) => {
        item.name = Agent.Name.make("Research")
        item.description =
          "Research mode. Investigates the codebase and the web and reports findings with sources, without making changes."
        item.mode = "primary"
        item.instructions = RESEARCH
        readOnly(item)
        item.permissions.push({ action: "webfetch", resource: "*", effect: "allow" })
        item.permissions.push({ action: "websearch", resource: "*", effect: "allow" })
      })

      // Each message runs with the permissions of the mode it is routed to. Auto itself is only used where no message
      // is routed (such as an automation's authorization), so it denies everything except asking a question.
      editor.update(modeID(Mode.AUTO), (item) => {
        item.name = Agent.Name.make("Auto")
        item.description = "Auto mode. Picks Build, Plan, Goal, Reasoning, or Research for each message."
        item.mode = "primary"
        item.permissions.push({ action: "*", resource: "*", effect: "deny" })
        item.permissions.push({ action: "question", resource: "*", effect: "allow" })
      })

      // Chooses a mode for a message in auto mode. It only answers with a mode name, so it may use no tools.
      editor.update(modeID("mode-router"), (item) => {
        item.name = Agent.Name.make("Mode router")
        item.mode = "primary"
        item.hidden = true
        item.system = ROUTER
        item.permissions.push({ action: "*", resource: "*", effect: "deny" })
      })
    })
  }),
})
