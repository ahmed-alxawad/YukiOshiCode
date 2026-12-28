// `yukioshi dump [--out FILE]`: writes a local, redacted diagnostic file. Nothing is sent anywhere.
import { EOL } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import {
  currentLogFile,
  diagnosticText,
  reportFileName,
  reportFolder,
  serviceState,
  tailLines,
  versionLines,
  writePrivateFile,
} from "../../../support/diagnostics"

export default Runtime.handler(
  Commands.commands.dump,
  Effect.fn("cli.dump")(function* (input) {
    const header = [...(yield* versionLines()), `background service: ${yield* serviceState()}`]
    const tail = yield* Effect.promise(() => tailLines(currentLogFile(), 200))
    const file = input.out._tag === "Some" ? input.out.value : path.join(reportFolder(), reportFileName("yukioshi-dump"))
    yield* Effect.promise(() => writePrivateFile(file, diagnosticText(header, tail)))
    process.stdout.write(`diagnostic file written (private to you, not sent anywhere): ${file}${EOL}`)
  }),
)
