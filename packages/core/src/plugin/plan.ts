export * as PlanPlugin from "./plan.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import { define } from "@yukioshi/plugin/effect/plugin"
import { Agent } from "@yukioshi/schema/agent"
import { ConfigBrowser } from "@yukioshi/schema/config/browser"
import { ConfigBrowserControl } from "@yukioshi/schema/config/browser-control"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import path from "path"
import { Permission } from "../permission.js"

const plan = Agent.ID.make("plan")

const selected = (directory: string) => `You are in Plan mode. Discuss the plan with the user directly in the conversation. Do not create or update plan files unless the user explicitly asks you to; when they do, write them only as Markdown (.md) files in one of:
.yukioshi/plans (in the project)
${directory}

Do not modify any other files, with edits or with shell commands (for example sed, tee, a redirect or rm), and do not ask a subagent to do so.

You remain in Plan mode until the user switches agents. If the user asks you to implement changes, do not do so. Tell them they need to switch agents.`

const unselected = `You are no longer the Plan agent, so you are NO LONGER in Plan mode. The previous Plan restrictions no longer apply. Any Plan mode instructions from earlier in this conversation are no longer active.`

export const Plugin = define({
  id: "yukioshi.plan",
  effect: Effect.fn(function* (ctx) {
    const global = yield* Global.Service
    const directory = path.join(global.data, "plans")
    yield* ctx.agent.transform((editor) => {
      editor.update(plan, (item) => {
        item.name = Agent.Name.make("Plan")
        item.description = "Read-only agent for exploring the codebase and planning work before implementation."
        item.mode = "primary"
        item.instructions = { selected: selected(directory), unselected }
        item.permissions.push({ action: "question", resource: "*", effect: "allow" })
        item.permissions.push({ action: "edit", resource: "*", effect: "deny" })
        // The fork's plan files: Markdown only, in the project's plan folders or the data folder's.
        for (const folder of [path.join(".yukioshi", "plans"), path.join(".opencode", "plans"), directory])
          item.permissions.push({ action: "edit", resource: path.join(folder, "*.md"), effect: "allow" })
        item.permissions.push({ action: "external_directory", resource: path.join(directory, "*"), effect: "allow" })
        item.permissions.push({ action: "delegate", resource: "*", effect: "deny" })
        // A subagent does not get these rules, so the one that can change the project is not offered.
        item.permissions.push({ action: "subagent", resource: "general", effect: "deny" })
        // Refreshing the code graph runs the configured command, which may write files.
        item.permissions.push({ action: "code_graph", resource: "refresh", effect: "deny" })
        // Plan mode does not act on browser pages; a user rule that names the tools still comes after this and wins.
        item.permissions.push(...ConfigBrowser.planPermissions)
        item.permissions.push(...ConfigBrowserControl.planPermissions)
      })
    })

    yield* ctx.tool.hook("execute.after", (event) => {
      if (event.agent !== plan) return Effect.void
      if (event.status !== "error") return Effect.void
      if (event.tool !== "edit" && event.tool !== "write" && event.tool !== "patch") return Effect.void
      if (!(event.error.error instanceof Permission.BlockedError)) return Effect.void
      event.error = new ToolFailure({
        message: `Cannot use ${event.tool} to modify files outside the Plan directory: ${directory}`,
      })
      return Effect.void
    })
  }),
})
