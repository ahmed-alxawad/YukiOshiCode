import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say, setEnabled } from "../../../schedule/command"

export default Runtime.handler(Commands.commands.schedule.commands.enable, (input) =>
  report(
    Effect.tryPromise({ try: () => setEnabled(input.id, true), catch: (cause) => cause }).pipe(
      Effect.map((job) => say(`Enabled scheduled job ${job.id} (${job.name}).`)),
    ),
  ),
)
