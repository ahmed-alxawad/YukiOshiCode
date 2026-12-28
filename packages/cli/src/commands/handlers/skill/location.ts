import path from "node:path"
import { Effect } from "effect"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"

// Runs a promise and turns a rejection into a failure that the CLI prints, not a defect.
export const attempt = <A>(run: () => Promise<A>) =>
  Effect.tryPromise({
    try: run,
    catch: (error) => (error instanceof Error ? error : new Error(String(error))),
  })

// Skills go into the global config folder, or into the project's .opencode folder, which is the project
// folder the config loader reads. Installing into a project needs that project to be trusted.
export const skillRoot = Effect.fn("cli.skill.root")(function* (input: {
  readonly global: boolean
  readonly project: boolean
  readonly install: boolean
}) {
  if (input.global && input.project)
    return yield* Effect.fail(new Error("--global and --project cannot be combined. Pick one install location."))
  const global = yield* Global.Service
  if (!input.project) return path.join(global.config, "skills")
  const top = yield* Effect.promise(() => ProjectTrust.canonical(process.cwd()))
  if (input.install) {
    const status = yield* Effect.promise(() => ProjectTrust.status(top, global.state))
    if (status !== "trusted")
      return yield* Effect.fail(new Error(`${top} is not trusted, so skills cannot be installed into it. Trust the project first.`))
  }
  return path.join(top, ".opencode", "skills")
})
