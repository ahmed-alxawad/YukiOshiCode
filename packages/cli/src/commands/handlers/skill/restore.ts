import { EOL } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { restoreSkill, upkeepPaths } from "../../../skill/upkeep"
import { attempt } from "./location"

export default Runtime.handler(
  Commands.commands.skill.commands.restore,
  Effect.fn("cli.skill.restore")(function* (input) {
    const global = yield* Global.Service
    const target = yield* attempt(() => restoreSkill(input.name, upkeepPaths(global)))
    process.stdout.write(`Restored ${input.name} to ${target}${EOL}`)
  }),
)
