// `yukioshi debug vm-image pull <image>`: shows the agent image of the optional VM and pulls it only after a yes at a terminal.
import { EOL } from "os"
import { createInterface } from "node:readline/promises"
import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { checkImageName, pullImage, runProgram } from "../../../../agents/vm-image"

export default Runtime.handler(
  Commands.commands.debug.commands["vm-image"].commands.pull,
  Effect.fn("cli.debug.vm-image.pull")(function* (input) {
    try {
      checkImageName(input.image)
    } catch (error) {
      process.stderr.write(`${error instanceof Error ? error.message : String(error)}${EOL}`)
      process.exitCode = 2
      return
    }
    const result = yield* Effect.promise(() =>
      pullImage({
        engine: input.engine,
        image: input.image,
        yes: input.yes,
        terminal: process.stdin.isTTY === true && process.stdout.isTTY === true,
        ask: async (question) => {
          const rl = createInterface({ input: process.stdin, output: process.stdout })
          try {
            return await rl.question(question)
          } finally {
            rl.close()
          }
        },
        run: runProgram,
        write: (line) => process.stdout.write(`${line}${EOL}`),
      }),
    )
    if (result.status === "failed") process.exitCode = result.code
  }),
)
