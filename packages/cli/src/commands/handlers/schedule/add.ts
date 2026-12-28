import { Effect, Option } from "effect"
import fs from "node:fs/promises"
import path from "node:path"
import { nextRun, presetToCron, schedulerWarning, validateCron, type ScheduleJob } from "@yukioshi/core/schedule/index"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import {
  commit,
  envOnlyKeys,
  generateId,
  localTime,
  report,
  resolveAddSource,
  say,
  withJobs,
} from "../../../schedule/command"
import { jobMode } from "../../../schedule/runner"

const add = async (input: Runtime.Input<typeof Commands.commands.schedule.commands.add>) => {
  const auto = input.auto
  const review = input.review
  if (auto && review)
    throw new Error("Use either --auto or --review, not both. --auto approves everything; --review lets a small model decide.")
  const source = resolveAddSource({
    cron: Option.getOrUndefined(input.cron),
    prompt: Option.getOrUndefined(input.prompt),
    blueprint: Option.getOrUndefined(input.blueprint),
  })
  const prompt = source.prompt
  if (!prompt.trim())
    throw new Error(
      'The prompt is empty, so there is nothing to run. Give the text to send, for example `yukioshi schedule add "0 9 * * 1-5" "summarize recent commits"`.',
    )
  const model = Option.getOrUndefined(input.model)
  if (model && !/^[^/\s]+\/\S+$/.test(model))
    throw new Error(
      `Invalid --model "${model}". Use provider/model, for example anthropic/claude-sonnet-4-5; \`yukioshi models\` lists them.`,
    )

  let parsed
  try {
    // A preset ("every 30m", "daily 09:00", "weekly mon 09:00") becomes its cron expression before validation.
    parsed = validateCron(presetToCron(source.schedule) ?? source.schedule)
  } catch (cause) {
    const message = cause instanceof Error ? cause.message : String(cause)
    throw new Error(
      `${message}. Write the schedule as 5 fields, minute hour day-of-month month day-of-week, for example "0 9 * * 1-5" (09:00 on weekdays) or "*/30 * * * *" (every 30 minutes), in quotes.`,
    )
  }

  const directory = path.resolve(Option.getOrUndefined(input.dir) ?? process.cwd())
  const isDirectory = await fs.stat(directory).then(
    (stat) => stat.isDirectory(),
    () => false,
  )
  if (!isDirectory)
    throw new Error(
      `The directory ${directory} does not exist, so the job could not run there. Pass an existing folder with --dir, or run the command from inside the project.`,
    )

  const id = generateId()
  const name = Option.getOrUndefined(input.name)?.trim() || source.name || prompt.trim().slice(0, 30) || `job-${id}`
  const job: ScheduleJob = {
    id,
    name,
    cron: parsed.raw,
    prompt,
    directory,
    model,
    agent: Option.getOrUndefined(input.agent),
    auto,
    ...(review ? { review: true } : {}),
    enabled: true,
    createdAt: Date.now(),
  }

  await withJobs(async (jobs) => {
    jobs.push(job)
    await commit(jobs)
  })

  say(`Added scheduled job ${job.id} (${job.name})`)
  say(`Schedule: ${job.cron} (next run: ${localTime(nextRun(parsed))})`)
  say(`Directory: ${job.directory}`)
  say(`Prompt sent on each run: ${job.prompt}`)
  say(`Permissions: ${jobMode(job)} (the job never gets more than the flags you typed)`)
  say("Cost: each run uses model tokens and counts against your provider spending.")
  say(`Remove it with: yukioshi schedule remove ${job.id}`)
  const warning = schedulerWarning()
  if (warning) say(warning)
  const keys = envOnlyKeys()
  if (process.platform !== "win32" && keys.length > 0)
    say(
      `Note: scheduled runs do not load your shell profile, so ${keys.join(", ")} will not be set for them. Store keys with \`yukioshi providers login\` so scheduled runs can use them.`,
    )
}

export default Runtime.handler(Commands.commands.schedule.commands.add, (input) =>
  report(Effect.tryPromise({ try: () => add(input), catch: (cause) => cause })),
)
