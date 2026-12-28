import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say, setEnabled } from "../../../schedule/command"

export default Runtime.handler(Commands.commands.schedule.commands.disable, (input) =>
  report(
    Effect.tryPromise({ try: () => setEnabled(input.id, false), catch: (cause) => cause }).pipe(
      Effect.map((job) => say(`Disabled scheduled job ${job.id} (${job.name}).`)),
    ),
  ),
)
