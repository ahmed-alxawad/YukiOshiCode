/**
 * The sandbox as the file tools and the shell tool of this package see it. The policy itself lives in
 * `@yukioshi/core/shell-sandbox`, which the other shell tool uses too.
 */
import type { InstanceContext } from "../project/instance-context"
import type { ConfigSandboxV1 } from "@yukioshi/core/v1/config/sandbox"
import { ShellSandbox } from "@yukioshi/core/shell-sandbox"
import { GitWriteGuard } from "@yukioshi/core/git-write-guard"
import * as Sandbox from "@yukioshi/sandbox"
import { Effect } from "effect"

export type State = ShellSandbox.State
export const sandboxProfile: (instance: InstanceContext, cfg: ConfigSandboxV1.Info | undefined) => Sandbox.Profile =
  ShellSandbox.profile
export const sandboxState: (
  instance: InstanceContext,
  cfg: ConfigSandboxV1.Info | undefined,
  remote?: boolean,
) => Effect.Effect<State> = ShellSandbox.state

/**
 * Fails if a file tool may not write `filepath`. The places git runs programs from are refused under every
 * setting. With `enabled: true` the tools are also held to the write boundary of shell commands. A sandbox
 * that is only on by default leaves them to the permission rules, which the user answered for this write.
 */
export function assertSandboxWrite(
  filepath: string,
  instance: InstanceContext,
  cfg: ConfigSandboxV1.Info | undefined,
): Effect.Effect<void> {
  return Effect.gen(function* () {
    const state = yield* sandboxState(instance, cfg)
    if (state.kind === "on" && state.required) yield* assertBoundary(filepath, state.profile)

    const refusal = GitWriteGuard.refusal(filepath)
    if (refusal) return yield* Effect.die(new Error(refusal))
  })
}

function assertBoundary(filepath: string, shell: Sandbox.Profile) {
  // Under the required sandbox the file tools have no reason to write into `.git` at all.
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
