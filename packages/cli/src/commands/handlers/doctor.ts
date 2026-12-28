import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { databasePath } from "../../database-path"
import { runDoctor } from "../../doctor"
import { embeddedBackend } from "../../agent-backend/embedded"
import { formatDoctorReport } from "../../doctor-format"
import { Runtime } from "../../framework/runtime"
import { Commands } from "../commands"

export default Runtime.handler(Commands.commands.doctor, (input) =>
  Effect.promise(async () => {
    const report = await runDoctor({
      network: input.network,
      backend: embeddedBackend,
      paths: { config: Global.Path.config, state: Global.Path.state, database: databasePath(Global.Path.data) },
    })
    process.stdout.write(formatDoctorReport(report, input.format))
    if (!report.ok) process.exitCode = 1
  }),
)
