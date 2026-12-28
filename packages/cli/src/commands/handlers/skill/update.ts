import { oneLine } from "../../../support/terminal"
import { EOL } from "node:os"
import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { updateSkill } from "../../../skill/update"
import { Global } from "@yukioshi/util/global"
import { attempt, skillRoot } from "./location"
import { backupRoot, describeBackup } from "../../../skill/backup"

export default Runtime.handler(
  Commands.commands.skill.commands.update,
  Effect.fn("cli.skill.update")(function* (input) {
    const root = yield* skillRoot({ global: input.global, project: input.project, install: true })
    const global = yield* Global.Service
    const result = yield* attempt(() =>
      updateSkill({ name: input.name, root, force: input.force, backupRoot: backupRoot(global.data) }),
    )
    if (result.status === "up-to-date") {
      process.stdout.write(`${result.name} is already up to date.${EOL}`)
      return
    }
    process.stdout.write(`Updated ${result.name}: ${result.changed.length} file(s) changed.${EOL}`)
    for (const file of result.changed) process.stdout.write(`  ${oneLine(file)}${EOL}`)
    if (result.backup) process.stdout.write(describeBackup(result.name, result.backup))
  }),
)
