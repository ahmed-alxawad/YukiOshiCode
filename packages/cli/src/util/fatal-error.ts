// What the user reads when a command fails: the sentence the failure carries, without a stack. An error nothing
// expected says so and tells how to get more detail; `--log-level debug` shows the whole cause.
import { Redact } from "@yukioshi/core/redact"
import { Cause } from "effect"
import { errorMessage } from "./error"

// These mean a fault in the program, not something the user was told on purpose.
const FAULTS = ["TypeError", "ReferenceError", "RangeError", "SyntaxError"]

/** True when the user asked for debug output on the command line (`--log-level debug`). */
export function debugRequested(argv: readonly string[]) {
  return argv.some((arg, i) => /^--log-level(=|$)/i.test(arg) && /(=|^)(debug|trace|all)$/i.test(arg.includes("=") ? arg : (argv[i + 1] ?? "")))
}

function describe(cause: Cause.Cause<unknown>, debug: boolean) {
  if (debug) return Cause.pretty(cause)
  const error = Cause.squash(cause)
  if (error instanceof Error && error.message && !FAULTS.includes(error.name)) return error.message
  return [
    "YukiOshi hit an error it has no specific advice for:",
    errorMessage(error),
    "Run the same command again with `--print-logs --log-level debug` for details. If it keeps happening, report it with that output (API keys are masked in it).",
  ].join("\n")
}

export function formatFatalError(cause: Cause.Cause<unknown>, debug = false) {
  return Redact.scrubKnown(Redact.mask(describe(cause, debug)))
}
