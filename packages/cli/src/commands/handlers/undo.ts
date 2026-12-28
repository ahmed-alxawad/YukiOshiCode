import { undoLastTurn } from "@yukioshi/core/checkpoint/git"
import { Option } from "effect"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { report, say } from "../../checkpoint/command"

export default Runtime.handler(Commands.commands.undo, (input) =>
  report(
    () => undoLastTurn({ directory: process.cwd(), sessionID: Option.getOrUndefined(input.session) }),
    (result) =>
      say(
        `Undid checkpoint ${result.checkpoint.slice(0, 12)} of session ${result.sessionID}` +
          (result.droppedCommit ? ", and dropped its auto-commit." : "."),
      ),
  ),
)
