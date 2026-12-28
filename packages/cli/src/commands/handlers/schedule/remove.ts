import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { removeJob, report, say } from "../../../schedule/command"

export default Runtime.handler(Commands.commands.schedule.commands.remove, (input) =>
  report(
    Effect.tryPromise({ try: () => removeJob(input.id), catch: (cause) => cause }).pipe(
      Effect.map((job) => say(`Removed scheduled job ${job.id} (${job.name}).`)),
    ),
  ),
)
