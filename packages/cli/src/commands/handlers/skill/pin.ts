import { EOL } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { pinSkill, upkeepPaths } from "../../../skill/upkeep"
import { attempt } from "./location"

export default Runtime.handler(
  Commands.commands.skill.commands.pin,
  Effect.fn("cli.skill.pin")(function* (input) {
    const global = yield* Global.Service
    const result = yield* attempt(() => pinSkill(input.name, upkeepPaths(global)))
    process.stdout.write(`${result === "pinned" ? "Pinned" : "Already pinned:"} ${input.name}${EOL}`)
  }),
)
