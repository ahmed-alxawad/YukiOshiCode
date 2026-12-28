import { EOL } from "node:os"
import type { Verification } from "@yukioshi/schema/verification"
import { runVerificationPipeline, type VerificationClient } from "@yukioshi/core/verification/runner"

export interface PostTurnVerificationOptions {
  readonly cwd: string
  readonly client: VerificationClient
  readonly sessionID: string
  /** `--skip-verify`: report that checks were skipped instead of running them. */
  readonly skip?: boolean
  /** `--format json`: report only through `emit`, so stdout stays one JSON event per line. */
  readonly json?: boolean
  readonly emit?: (type: string, data: Record<string, unknown>) => void
  readonly out?: (line: string) => void
}

/** Formats the summary as one plain line, the same text the fork printed. */
export function formatVerificationOutput(summary: Verification.Summary) {
  return `Verification: ${summary.status} - ${summary.explanation}`
}

/**
 * Runs the core verification pipeline after a turn, prints its progress and result, and returns the summary.
 * Only the user's command line turns this on (`yukioshi run --verify`); no project config key does.
 */
export async function executePostTurnVerification(options: PostTurnVerificationOptions) {
  const out = options.out ?? ((line: string) => process.stdout.write(line + EOL))
  const text = !options.json
  const summary = await runVerificationPipeline({
    cwd: options.cwd,
    client: options.client,
    sessionID: options.sessionID,
    skip: options.skip,
    onStart: (planned) => {
      if (text && planned.length > 0) out(`Verifying: ${planned.map((check) => check.label).join(", ")}`)
    },
    onCheck: (check) => {
      if (text) out(`  ${check.status === "passed" ? "+" : check.status === "skipped" ? "-" : "x"} ${check.label} (${check.status}, ${Math.round(check.durationMs)} ms)`)
    },
  })
  options.emit?.("verification", { verification: summary })
  if (text) out(formatVerificationOutput(summary))
  return summary
}
