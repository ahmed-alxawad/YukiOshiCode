export * as InstructionTrust from "./instruction-trust.js"

import { Effect } from "effect"
import { containsDirectory } from "@yukioshi/util/path"
import { ConfigUntrusted } from "../config/untrusted.js"
import { Project } from "../project.js"
import { ProjectTrust } from "./trust.js"

export interface Scope {
  readonly directory: string
  readonly project: { readonly id: Project.ID; readonly directory: string }
}

/**
 * The folder whose trust decides the project's own instruction files (AGENTS.md, CLAUDE.md, `instructions` entries).
 * Same root the config loader uses for project settings, so one trust decision covers both.
 */
export function root(location: Scope) {
  return ConfigUntrusted.trustRoot(
    location.directory,
    location.project.id === Project.ID.global ? undefined : location.project.directory,
  )
}

/**
 * Whether the user trusted this project as it is now. Anything unreadable counts as not trusted. The user's own
 * global instruction files do not depend on this.
 */
export const trusted = (location: Scope, stateDir: string) =>
  Effect.promise(() =>
    ProjectTrust.canonical(root(location))
      .then((canonical) => ProjectTrust.status(canonical, stateDir))
      .then(
        (status) => status === "trusted",
        () => false,
      ),
  )

/**
 * Whether a file on this machine, inside the project, is blocked from loading as instructions because the project is
 * not trusted. Trust is a decision about local folders, so files of another environment are not decided here.
 */
export const blocks = (location: Scope, stateDir: string, file: string, local: boolean) =>
  local && containsDirectory(root(location), file)
    ? trusted(location, stateDir).pipe(Effect.map((ok) => !ok))
    : Effect.succeed(false)
