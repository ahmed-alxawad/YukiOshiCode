import { EOL } from "os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { formatText, validateAgents } from "../../../agent/validate"

export default Runtime.handler(
  Commands.commands.agent.commands.validate,
  Effect.fn("cli.agent.validate")(function* (input) {
    const report = validateAgents({
      cwd: process.cwd(),
      configDir: Global.Path.config,
      home: Global.Path.home,
    })
    if (input.format === "json") {
      process.stdout.write(
        JSON.stringify(
          {
            files: report.files.map((file) => ({ file: file.file, name: file.name, errors: file.errors, warnings: file.warnings })),
            errors: report.errors,
            warnings: report.warnings,
          },
          null,
          2,
        ) + EOL,
      )
    } else {
      process.stdout.write(formatText(report))
    }
    if (report.errors > 0) process.exitCode = 1
  }),
)
