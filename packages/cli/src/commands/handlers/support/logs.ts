// `yukioshi logs [--lines N]`: prints the log file path and its last lines, with secrets masked.
import { EOL } from "node:os"
import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { currentLogFile, tailLines } from "../../../support/diagnostics"

export default Runtime.handler(
  Commands.commands.logs,
  Effect.fn("cli.logs")(function* (input) {
    const file = currentLogFile()
    const lines = yield* Effect.promise(() => tailLines(file, input.lines))
    process.stdout.write(`log file: ${file}${EOL}`)
    if (lines.length === 0) process.stdout.write(`no log lines yet${EOL}`)
    else process.stdout.write(lines.join(EOL) + EOL)
  }),
)
