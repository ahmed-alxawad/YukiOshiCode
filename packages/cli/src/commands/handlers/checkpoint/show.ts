import { showCheckpoint } from "@yukioshi/core/checkpoint/git"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say } from "../../../checkpoint/command"

export default Runtime.handler(Commands.commands.checkpoint.commands.show, (input) =>
  report(
    () => showCheckpoint(process.cwd(), input.id),
    (text) => say(text.trimEnd()),
  ),
)
