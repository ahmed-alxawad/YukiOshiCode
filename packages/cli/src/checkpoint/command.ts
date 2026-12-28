import { Effect } from "effect"
import { EOL } from "node:os"
import type { CheckpointInfo } from "@yukioshi/core/checkpoint/git"
import { errorMessage } from "../util/error"

export function say(message: string) {
  process.stdout.write(message + EOL)
}

/** One line per checkpoint: short id, time in UTC, number of files, and the first line of its prompt. */
export function checkpointLine(item: CheckpointInfo) {
  const subject = item.message.split(/\r?\n/, 1)[0] ?? ""
  const when = new Date(item.time * 1000).toISOString().replace("T", " ").slice(0, 16)
  return `${item.id.slice(0, 12)}  ${when}  ${item.files.length} files  ${subject}`
}

/** Runs one checkpoint action and prints its result; a failure goes to stderr with exit code 1. */
export function report<A>(action: () => A, print: (value: A) => void) {
  return Effect.try({ try: action, catch: (cause) => cause }).pipe(
    Effect.map(print),
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  )
}
