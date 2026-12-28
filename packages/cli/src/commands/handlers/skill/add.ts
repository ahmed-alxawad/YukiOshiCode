import { oneLine } from "../../../support/terminal"
import { EOL } from "node:os"
import { readFile } from "node:fs/promises"
import { Effect, Option } from "effect"
import { Global } from "@yukioshi/util/global"
import * as SkillInstall from "@yukioshi/core/skill/install"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { attempt, skillRoot } from "./location"
import { backupRoot, describeBackup } from "../../../skill/backup"

// One source per line; blank lines and "#" comments (whole line, or after whitespace) are ignored.
export function parseSourceList(text: string) {
  return text
    .split(/\r?\n/)
    .map((line) => line.replace(/(^|\s)#.*$/, "").trim())
    .filter(Boolean)
}

export default Runtime.handler(
  Commands.commands.skill.commands.add,
  Effect.fn("cli.skill.add")(function* (input) {
    const fromFile = Option.getOrUndefined(input.fromFile)
    const fileSources = fromFile
      ? parseSourceList(yield* attempt(() => readFile(fromFile, "utf8")))
      : []
    const sources = [...input.sources, ...fileSources]
    if (!sources.length)
      return yield* Effect.fail(
        new Error(
          "skill add needs a source. Example: `yukioshi skill add https://github.com/owner/skills-repo ./my-skills team.zip`, or `--from-file skills.txt`.",
        ),
      )
    const select = Option.getOrUndefined(input.select)
      ?.split(",")
      .map((item) => item.trim())
      .filter(Boolean)
    const root = yield* skillRoot({ global: input.global, project: input.project, install: !input.list })
    const global = yield* Global.Service
    const outcomes = yield* attempt(() =>
      SkillInstall.addMany({
        sources,
        name: Option.getOrUndefined(input.name),
        select,
        force: input.force,
        listOnly: input.list,
        root,
        backupRoot: backupRoot(global.data),
      }),
    )
    for (const item of outcomes) {
      const label = { installed: "installed", skipped: "skipped", failed: "failed", found: "found" }[item.status]
      const detail = item.reason ?? item.skills.join(", ")
      const target = item.name && !input.list ? ` -> ${item.name}` : ""
      process.stdout.write(oneLine(`${label.padEnd(10)} ${item.source}${target}${detail ? `  ${detail}` : ""}`) + EOL)
      if (item.backup && item.name) process.stdout.write(describeBackup(item.name, item.backup))
    }
    const count = (status: string) => outcomes.filter((item) => item.status === status).length
    process.stdout.write(
      (input.list
        ? `${count("found")} source(s) listed, ${count("failed")} failed. Nothing was installed.`
        : `${count("installed")} installed, ${count("skipped")} skipped, ${count("failed")} failed. Only the Markdown was kept; nothing from the sources was run.`) +
        EOL,
    )
    if (count("failed")) return yield* Effect.fail(new Error(`${count("failed")} source(s) failed.`))
  }),
)
