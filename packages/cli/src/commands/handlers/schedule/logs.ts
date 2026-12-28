import { Effect } from "effect"
import fs from "node:fs/promises"
import { findJob, getRunLogs } from "@yukioshi/core/schedule/index"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { notFound, report, say } from "../../../schedule/command"

const logs = async (id: string) => {
  const job = await findJob(id)
  if (!job) throw notFound(id)
  const entries = await getRunLogs(job.id)
  if (entries.length === 0) return say(`No logs found for job ${job.id}.`)
  const latest = entries[0]!
  process.stdout.write((await fs.readFile(latest.path, "utf8")) + "\n")
  if (entries.length > 1)
    say(`\n[${entries.length} past runs available for job ${job.id}. Showing most recent: ${latest.filename}]`)
}

export default Runtime.handler(Commands.commands.schedule.commands.logs, (input) =>
  report(Effect.tryPromise({ try: () => logs(input.id), catch: (cause) => cause })),
)
