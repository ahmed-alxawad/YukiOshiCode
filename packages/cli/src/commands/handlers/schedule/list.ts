import { Effect } from "effect"
import { loadJobs, nextRun } from "@yukioshi/core/schedule/index"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { localTime, report, say } from "../../../schedule/command"

const list = async () => {
  const jobs = await loadJobs()
  if (jobs.length === 0) return say("No scheduled jobs.")
  for (const job of jobs) {
    let next = "disabled"
    if (job.enabled) {
      try {
        next = localTime(nextRun(job.cron))
      } catch {
        next = "invalid schedule"
      }
    }
    const status = job.enabled ? "enabled" : "disabled"
    const last = job.lastResult ? `  [last: ${job.lastResult}]` : ""
    say(`${job.id}  "${job.name}"  ${job.cron}  next: ${next}  dir: ${job.directory}  [${status}]${last}`)
  }
}

export default Runtime.handler(Commands.commands.schedule.commands.list, () =>
  report(Effect.tryPromise({ try: list, catch: (cause) => cause })),
)
