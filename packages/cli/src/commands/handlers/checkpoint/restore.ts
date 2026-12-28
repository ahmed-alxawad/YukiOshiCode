import { restoreCheckpoint } from "@yukioshi/core/checkpoint/git"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say } from "../../../checkpoint/command"

export default Runtime.handler(Commands.commands.checkpoint.commands.restore, (input) =>
  report(
    () => restoreCheckpoint({ directory: process.cwd(), id: input.id, yes: input.yes, sessionID: "manual" }),
    (root) => say(`Restored checkpoint ${input.id} in ${root}. A safety checkpoint was saved first.`),
  ),
)
