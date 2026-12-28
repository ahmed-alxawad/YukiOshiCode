import { EOL } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { unpinSkill, upkeepPaths } from "../../../skill/upkeep"
import { attempt } from "./location"

export default Runtime.handler(
  Commands.commands.skill.commands.unpin,
  Effect.fn("cli.skill.unpin")(function* (input) {
    const global = yield* Global.Service
    const result = yield* attempt(() => unpinSkill(input.name, upkeepPaths(global)))
    process.stdout.write(`${result === "unpinned" ? "Unpinned" : "Not pinned:"} ${input.name}${EOL}`)
  }),
)
