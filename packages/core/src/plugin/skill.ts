import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"
/// <reference path="../markdown.d.ts" />

export * as SkillPlugin from "./skill.js"

import { define, type Context } from "@yukioshi/plugin/effect/plugin"
import { Document } from "@yukioshi/schema/config"
import { Effect } from "effect"
import { AbsolutePath } from "../schema.js"
import { Skill } from "../skill.js"
import { Config } from "../config.js"
import { Environment } from "../environment/index.js"
import { Flag } from "../flag.js"
import { Global } from "@yukioshi/util/global"
import os from "os"
import yukioshiContent from "./skill/yukioshi.md" with { type: "text" }
import reportContent from "./skill/report.md" with { type: "text" }
import customizeContent from "./skill/customize-yukioshi.md" with { type: "text" }
import apiContent from "./skill/yukioshi-api.md" with { type: "text" }
import { files } from "./skill/yukioshi/api.js"

export const YukiOshiContent = yukioshiContent
export const ReportContent = reportContent
export const CustomizeContent = customizeContent

export const CustomizeDescription =
  "Use ONLY when the user is editing or creating YukiOshi's own configuration: yukioshi.json, yukioshi.jsonc, files under .yukioshi/, or files under ~/.config/yukioshi/. Legacy opencode.json, opencode.jsonc, and .opencode/ locations are also supported. Also use when creating or fixing YukiOshi agents, subagents, commands, skills, plugins, MCP servers, or permission rules. Do not use for the user's own application code, or for any project that is not configuring YukiOshi itself."

export const YukiOshiDescription =
  "Use this skill for any question about YukiOshi itself, including how YukiOshi works, using or configuring it, migrating from V1 to V2, troubleshooting it, developing plugins or integrations, using the YukiOshi SDK, clients, server, or API, and contributing to the YukiOshi codebase. Also use it for YukiOshi agents, commands, skills, tools, permissions, MCP servers, providers, models, themes, keybinds, formatters, the CLI, TUI, desktop app, and web app."
const REPORT_DESCRIPTION =
  "Use when the user wants to report an yukioshi issue or bug. Collect standard diagnostics, add user-specific reproduction context, and publish the issue with GitHub CLI."

export const Plugin = define({
  id: "yukioshi.skill",
  effect: Effect.fn(function* (ctx) {
    const reportContent = yield* reportContentWithDiagnostics(ctx.app)
    const environment = yield* Environment.Service
    // The API section and its files describe `yukioshi://` fetch, which only a local environment has.
    const api = environment.id === Environment.localID && (yield* Flag.enabled("yukioshi_api"))
    const skills = yield* Skill.Service
    // Skill.Service rather than ctx.skill, whose editor can't add a skill's files.
    yield* skills.transform((editor) => {
      editor.add(
        Skill.Info.make({
          id: Skill.ID.make("yukioshi"),
          name: Skill.Name.make("YukiOshi"),
          description: YukiOshiDescription,
          path: AbsolutePath.make("skill://yukioshi/SKILL.md"),
          // With yukioshi:// fetch, its API section points there instead of the `yukioshi api` command.
          content: api
            ? YukiOshiContent.replace(/## \[API\][^]*?(?=## \[Client\])/, `${apiContent}\n`)
            : YukiOshiContent,
        }),
        api ? files : undefined,
      )
      editor.add(
        Skill.Info.make({
          id: Skill.ID.make("customize-yukioshi"),
          name: Skill.Name.make("customize-yukioshi"),
          description: CustomizeDescription,
          path: AbsolutePath.make("skill://customize-yukioshi/SKILL.md"),
          content: CustomizeContent,
        }),
      )
      editor.add(
        Skill.Info.make({
          id: Skill.ID.make("report"),
          name: Skill.Name.make("Report"),
          description: REPORT_DESCRIPTION,
          path: AbsolutePath.make("skill://report/SKILL.md"),
          content: reportContent,
        }),
      )
    })
  }),
})

const reportContentWithDiagnostics = Effect.fn("SkillPlugin.reportContentWithDiagnostics")(function* (
  app: Context["app"],
) {
  const plugins = yield* configuredPlugins()
  // Under emulation on Windows ARM64, os.arch() reads x64 but PROCESSOR_IDENTIFIER still names the ARM host.
  const emulated =
    process.platform === "win32" && os.arch() === "x64" && process.env.PROCESSOR_IDENTIFIER?.startsWith("ARM")
  return [
    ReportContent,
    "",
    "## Runtime Diagnostics Snapshot",
    "",
    "These values were captured when the built-in report skill was registered. Verify them before publishing.",
    "",
    `- yukioshi version: ${app.version}`,
    `- install/channel: ${app.channel}`,
    `- OS: ${os.type()} ${os.release()} (${os.platform()} ${os.arch()}${emulated ? ", emulated on ARM64" : ""})`,
    `- Terminal: ${terminal()}`,
    `- Shell: ${shell()}`,
    `- Active plugins: ${plugins.length === 0 ? "None found in config" : plugins.join(", ")}`,
    `- Log directory: ${Global.Path.log}`,
  ].join("\n")
})

const configuredPlugins = Effect.fn("SkillPlugin.configuredPlugins")(function* () {
  const config = yield* Config.Service
  return (yield* config.entries())
    .filter((entry): entry is Document => entry.type === "document")
    .flatMap((entry) => entry.info.plugins ?? [])
    .map((entry) => (typeof entry === "string" ? entry : entry.package))
    .toSorted()
})

function terminal() {
  return (
    [
      process.env.TERM_PROGRAM ? `TERM_PROGRAM=${process.env.TERM_PROGRAM}` : undefined,
      process.env.TERM ? `TERM=${process.env.TERM}` : undefined,
      process.env.COLORTERM ? `COLORTERM=${process.env.COLORTERM}` : undefined,
    ]
      .filter((item): item is string => item !== undefined)
      .join(", ") || "Unavailable: terminal environment variables are not set"
  )
}

function shell() {
  // Windows always reports cmd.exe in the Windows folder: ComSpec comes from the environment, which a project or
  // agent config can set.
  if (process.platform === "win32") return windowsSystemProgram("cmd.exe")
  return process.env.SHELL ?? "Unavailable: shell environment variable is not set"
}
