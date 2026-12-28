import { EOL } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { archiveSkill, upkeepPaths } from "../../../skill/upkeep"
import { attempt } from "./location"

export default Runtime.handler(
  Commands.commands.skill.commands.archive,
  Effect.fn("cli.skill.archive")(function* (input) {
    const global = yield* Global.Service
    const target = yield* attempt(() => archiveSkill(input.name, upkeepPaths(global)))
    process.stdout.write(`Archived ${input.name} to ${target} (not loaded; restore with yukioshi skill restore ${input.name})${EOL}`)
  }),
)
