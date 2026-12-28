import { Effect } from "effect"
import { ProjectTrust } from "@yukioshi/core/project/trust"

/**
 * What a user does before a project's config may set flags or other settings that loosen a check. Call it after the
 * project files are written: trust covers their content.
 */
export const trustProject = (directory: string, state: string) =>
  Effect.promise(async () => ProjectTrust.grant(await ProjectTrust.canonical(directory), state))
