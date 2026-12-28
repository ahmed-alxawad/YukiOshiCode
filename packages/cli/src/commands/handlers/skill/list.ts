import { EOL } from "node:os"
import { Effect } from "effect"
import * as SkillInstall from "@yukioshi/core/skill/install"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { attempt, skillRoot } from "./location"

export default Runtime.handler(
  Commands.commands.skill.commands.list,
  Effect.fn("cli.skill.list")(function* (input) {
    const root = yield* skillRoot({ global: input.global, project: input.project, install: false })
    const items = yield* attempt(() => SkillInstall.list(root))
    if (!items.length) process.stdout.write(`No skills installed from git. Add one with: yukioshi skill add <git-url>${EOL}`)
    for (const item of items) {
      process.stdout.write(`${item.name}  ${item.url}${EOL}`)
      process.stdout.write(`  skills: ${item.skills.join(", ")}${EOL}`)
    }
  }),
)
