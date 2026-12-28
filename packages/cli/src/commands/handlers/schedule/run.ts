import { Effect } from "effect"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
import { report, say } from "../../../schedule/command"
import { runJob, type RunJobResult } from "../../../schedule/runner"

const finished = (id: string, result: RunJobResult) => {
  if (result.status === "skipped: already running") return say("Job is already running. Skipped.")
  if (result.status === "skipped: budget") return say("Job run skipped: spending limit (budget) reached.")
  if (result.status === "skipped: disabled") return say("Job is disabled. Skipped.")
  if (result.status === "failed")
    throw new Error(
      `Job failed: ${result.error ?? "unknown error"}. Run \`yukioshi schedule logs ${id}\` to see the full output.`,
    )
  say(`Job ${id} finished successfully.`)
}

export default Runtime.handler(Commands.commands.schedule.commands.run, (input) =>
  report(
    Effect.gen(function* () {
      // A scheduled run uses the background service when it is up, and otherwise a private server for this run.
      const server = yield* ServerConnection.resolve({ autostart: false })
      // SIGINT and SIGTERM interrupt this fiber; the run then stops its session and waits for its jobs.
      const result = yield* Effect.callback<RunJobResult, unknown>((resume) => {
        const controller = new AbortController()
        runJob(input.id, { endpoint: server.endpoint, standalone: server.standalone, signal: controller.signal }).then(
          (value) => resume(Effect.succeed(value)),
          (error) => resume(Effect.fail(error)),
        )
        return Effect.sync(() => controller.abort())
      })
      return yield* Effect.try({ try: () => finished(input.id, result), catch: (cause) => cause })
    }),
  ),
)
