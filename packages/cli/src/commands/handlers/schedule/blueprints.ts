import { Effect } from "effect"
import { BLUEPRINTS, blueprintCron } from "@yukioshi/core/schedule/index"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say } from "../../../schedule/command"

// Lists the ready-made tasks only. It reads the blueprint data and writes nothing: no job, no system scheduler entry.
const blueprints = async () => {
  for (const blueprint of BLUEPRINTS) {
    say(`${blueprint.id}  "${blueprint.name}"  ${blueprintCron(blueprint)}`)
    say(`    ${blueprint.description}`)
    say(`    Prompt: ${blueprint.prompt}`)
  }
  say("Add one with `yukioshi schedule add --blueprint <id>`. Nothing is scheduled until you do.")
}

export default Runtime.handler(Commands.commands.schedule.commands.blueprints, () =>
  report(Effect.tryPromise({ try: blueprints, catch: (cause) => cause })),
)
