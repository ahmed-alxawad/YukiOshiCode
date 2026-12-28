import { Effect, Option } from "effect"
import { pruneCheckpoints } from "@yukioshi/core/checkpoint/git"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { report, say } from "../../../checkpoint/command"

const DAY_MILLISECONDS = 24 * 60 * 60 * 1000

/** `30d`, `12h` or `90m` in milliseconds; undefined when it is something else. */
export function ageMilliseconds(value: string) {
  const match = /^(\d+)\s*([dhm])$/.exec(value.trim())
  if (!match) return undefined
  return Number(match[1]) * { d: DAY_MILLISECONDS, h: 3_600_000, m: 60_000 }[match[2] as "d" | "h" | "m"]
}

export default Runtime.handler(Commands.commands.checkpoint.commands.prune, (input) => {
  const olderThan = Option.getOrUndefined(input.olderThan)
  const age = olderThan === undefined ? input.days * DAY_MILLISECONDS : ageMilliseconds(olderThan)
  if (age === undefined)
    return Effect.sync(() => {
      process.stderr.write(`Invalid --older-than value "${olderThan}". Use a number and a unit: 30d, 12h or 90m.\n`)
      process.exitCode = 1
    })
  return report(
    () => pruneCheckpoints(process.cwd(), age),
    (count) => say(`Removed ${count} checkpoint ${count === 1 ? "ref" : "refs"}.`),
  )
})
