/**
 * The sandbox as the file tools and the shell tool of this package see it. The policy itself lives in
 * `@yukioshi/core/shell-sandbox`, which the other shell tool uses too.
 */
import type { InstanceContext } from "../project/instance-context"
import type { ConfigSandboxV1 } from "@yukioshi/core/v1/config/sandbox"
import { ShellSandbox } from "@yukioshi/core/shell-sandbox"
import * as Sandbox from "@yukioshi/sandbox"
import { Effect } from "effect"

export type State = ShellSandbox.State
export const windowsNotice = ShellSandbox.windowsNotice
export const sandboxProfile: (instance: InstanceContext, cfg: ConfigSandboxV1.Info | undefined) => Sandbox.Profile =
  ShellSandbox.profile
export const sandboxState: (
  instance: InstanceContext,
  cfg: ConfigSandboxV1.Info | undefined,
  remote?: boolean,
  shell?: string,
) => Effect.Effect<State> = ShellSandbox.state

/**
 * Validates that `filepath` is permitted by the active sandbox policy.
 *
 * If sandbox is not enabled in `cfg`, this is a no-op.
 * If sandbox is enabled, checks `filepath` against `profile.filesystem.allowWrite`
 * (and denyWrite / denyNames) using `Sandbox.assertWrite()`.
 * Fails with an Error if the path is outside the allowed sandbox write paths.
 */
export function assertSandboxWrite(
  filepath: string,
  instance: InstanceContext,
  cfg: ConfigSandboxV1.Info | undefined,
): Effect.Effect<void> {
  if (!cfg?.enabled) return Effect.void
  // The file tools have no reason to write into `.git` at all. Shell commands may, so that git works.
  const shell = sandboxProfile(instance, cfg)
  const profile = { ...shell, filesystem: { ...shell.filesystem, denyNames: [".git"] } }
  return Sandbox.run(profile, Sandbox.assertWrite(filepath)).pipe(
    Effect.mapError((err) => {
      const detail =
        typeof err === "object" && err !== null && "description" in err && typeof err.description === "string"
          ? err.description
          : err instanceof Error
            ? err.message
            : String(err)
      return new Error(`Sandbox denied write access to ${filepath}: ${detail}`)
    }),
    Effect.orDie,
  )
}
