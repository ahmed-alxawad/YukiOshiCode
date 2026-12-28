import { listCheckpoints } from "@yukioshi/core/checkpoint/git"
import { Option } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { checkpointLine, report, say } from "../../../checkpoint/command"

export default Runtime.handler(Commands.commands.checkpoint.commands.list, (input) =>
  report(
    () => listCheckpoints(process.cwd(), Option.getOrUndefined(input.session)),
    (items) => {
      if (items.length === 0) return say("No checkpoints in this folder.")
      for (const item of items) say(checkpointLine(item))
    },
  ),
)
