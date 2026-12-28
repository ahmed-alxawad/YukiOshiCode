// Settings for every git call YukiOshi makes on its own: status, diffs, snapshots, checkpoints and project scans.
// They keep git from waiting for input or a credential prompt, from starting a file-system monitor that holds the
// output pipes open (Windows), and from running longer than the time limit. Commands that the user or an agent types
// are not run through here.
import { Duration } from "effect"
import os from "node:os"
import { childEnvironment } from "@yukioshi/util/child-env"

/** Time limit for one internal git call, in milliseconds. YUKIOSHI_GIT_TIMEOUT_MS overrides it. */
export function internalGitTimeout(): number {
  const raw = Number(process.env.YUKIOSHI_GIT_TIMEOUT_MS)
  return Number.isFinite(raw) && raw > 0 ? raw : 120_000
}

/** Stopped after this long once its time limit has passed. */
export const internalGitGrace = Duration.seconds(5)

// No hook and no program of the repository runs for an internal call: the hooks path points at a file that cannot hold
// hooks, the monitor is off, and external diff, text conversion and filters are not used by the calls that read output.
const INTERNAL_CONFIG = ["-c", "core.fsmonitor=false", "-c", `core.hooksPath=${os.devNull}`]

/** Arguments for an internal git call: the same command, without its hooks and file-system monitor. */
export function internalGitArgs(args: readonly string[]): string[] {
  return [...INTERNAL_CONFIG, ...args]
}

/**
 * The environment of an internal git call. Git never prompts: a stored credential still works, a missing one fails
 * with a message instead of waiting for a terminal or a credential dialog.
 */
export function internalGitEnvironment(
  extra: Record<string, string | undefined> = {},
  options?: { readonly interactive?: boolean },
): Record<string, string> {
  // A sync the user started (clone, fetch) may show the credential helper's own dialog, so it is not told to stay silent.
  if (options?.interactive) return childEnvironment({ extra })
  return childEnvironment({ extra: { ...extra, GIT_TERMINAL_PROMPT: "0", GCM_INTERACTIVE: "never" } })
}
