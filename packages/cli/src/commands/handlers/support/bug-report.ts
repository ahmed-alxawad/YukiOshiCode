// `yukioshi bug-report [--yes]`: asks first, then writes a redacted report file. Nothing is collected or sent.
import { EOL } from "node:os"
import { createInterface } from "node:readline/promises"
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
  Commands.commands["bug-report"],
  Effect.fn("cli.bug-report")(function* (input) {
    const file = path.join(reportFolder(), reportFileName("yukioshi-bug-report"))
    if (!input.yes) {
      const terminal = process.stdin.isTTY === true && process.stdout.isTTY === true
      if (!terminal) {
        process.stderr.write(`bug-report needs a terminal to ask, or pass --yes. Nothing was written.${EOL}`)
        process.exitCode = 2
        return
      }
      const answer = yield* Effect.promise(async () => {
        const rl = createInterface({ input: process.stdin, output: process.stdout })
        try {
          return await rl.question(`Write a redacted bug report to ${file}? It is kept on this computer and not sent. [y/N] `)
        } finally {
          rl.close()
        }
      })
      if (!/^y(es)?$/i.test(answer.trim())) {
        process.stdout.write(`Nothing was written.${EOL}`)
        return
      }
    }
    const header = [...(yield* versionLines()), `background service: ${yield* serviceState()}`]
    const tail = yield* Effect.promise(() => tailLines(currentLogFile(), 200))
    yield* Effect.promise(() => writePrivateFile(file, diagnosticText(header, tail)))
    process.stdout.write(`bug report written (private to you, not sent anywhere): ${file}${EOL}`)
  }),
)
