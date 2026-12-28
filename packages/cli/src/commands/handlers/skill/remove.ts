import { EOL } from "node:os"
import { Effect } from "effect"
import * as SkillInstall from "@yukioshi/core/skill/install"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { assertNotPinned, upkeepPaths } from "../../../skill/upkeep"
import { attempt, skillRoot } from "./location"
import { backupRoot, describeBackup } from "../../../skill/backup"

export default Runtime.handler(
  Commands.commands.skill.commands.remove,
  Effect.fn("cli.skill.remove")(function* (input) {
    const root = yield* skillRoot({ global: input.global, project: input.project, install: false })
    // Pins only apply to global skills, so a pinned global skill must be unpinned before it can be removed.
    if (!input.project) {
      const global = yield* Global.Service
      yield* attempt(() => assertNotPinned(input.name, upkeepPaths(global)))
    }
    const global = yield* Global.Service
    const backup = yield* attempt(() => SkillInstall.remove(input.name, root, backupRoot(global.data)))
    process.stdout.write(`Removed ${input.name}${EOL}`)
    if (backup) process.stdout.write(describeBackup(input.name, backup))
  }),
)
