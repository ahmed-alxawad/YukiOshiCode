import fs from "node:fs/promises"
import path from "node:path"
import * as SkillInstall from "@yukioshi/core/skill/install"
import * as SkillRecord from "@yukioshi/core/skill/record"
import { differences, hashTree, readBaseline, writeBaseline } from "./tree"

export type UpdateResult =
  | { readonly status: "up-to-date"; readonly name: string }
  | {
      readonly status: "updated"
      readonly name: string
      readonly changed: readonly string[]
      /** Set when the replaced copy had the user's changes: they were moved here, not deleted. */
      readonly backup?: SkillRecord.Backup
    }

// Re-fetches an installed skill source from the URL or folder it was installed from and replaces the installed copy.
// The old copy is replaced only when it still matches the baseline recorded at install (no local edits). Local edits,
// or a folder with no baseline, stop the update unless `force` is set; the source is never run, only read. With
// `force`, the replaced copy is moved to `backupRoot` when it has changes from the user (or no record exists).
export async function updateSkill(input: {
  readonly name: string
  readonly root: string
  readonly force?: boolean
  readonly backupRoot: string
  readonly add?: typeof SkillInstall.addMany
}): Promise<UpdateResult> {
  const installed = (await SkillInstall.list(input.root)).find((item) => item.name === input.name)
  if (!installed) throw new Error(`No installed skill source named "${input.name}"; see yukioshi skill list`)
  const dir = installed.directory
  const temp = await fs.mkdtemp(path.join(input.root, ".update-"))
  let keepTemp = false
  try {
    const stage = path.join(temp, "stage")
    const [outcome] = await (input.add ?? SkillInstall.addMany)({
      sources: [installed.url],
      name: input.name,
      force: true,
      root: stage,
    })
    if (!outcome || outcome.status !== "installed")
      throw new Error(`Could not fetch ${installed.url}: ${outcome?.reason ?? "no result"}. The installed copy was left as it was.`)

    const fresh = await hashTree(path.join(stage, input.name))
    const current = await hashTree(dir)
    const changed = differences(current, fresh)
    if (changed.length === 0) return { status: "up-to-date", name: input.name }

    const baseline = await readBaseline(dir)
    const localEdits = baseline ? differences(baseline, current) : undefined
    if (!input.force && (localEdits === undefined || localEdits.length > 0)) {
      const reason =
        localEdits === undefined
          ? `it was installed before update tracking existed, so local edits cannot be ruled out`
          : `it has local edits: ${localEdits.join(", ")}`
      throw new Error(`${input.name} would be overwritten because ${reason}. Re-run with --force to replace it.`)
    }

    // Swap the folders with renames inside the same parent, so a failure leaves the old copy in place.
    const old = path.join(temp, "old")
    await fs.rename(dir, old)
    try {
      await fs.rename(path.join(stage, input.name), dir)
    } catch (error) {
      await fs.rename(old, dir)
      throw error
    }
    await writeBaseline(dir).catch((error: unknown) => {
      // The old copy may hold the user's changes: keep it where it is instead of letting `finally` delete it.
      keepTemp = true
      throw new Error(`The new copy of ${input.name} is installed, but its record could not be written; the old copy is still at ${old}: ${error instanceof Error ? error.message : String(error)}`)
    })
    // Only now is the old copy retired: deleted when unchanged, otherwise moved to the backup folder.
    const backup = await SkillRecord.retire(old, {
      backupRoot: input.backupRoot,
      baseline,
      label: input.name,
      ignore: SkillRecord.SKILL_OWN_FILES,
    }).catch((error: unknown) => {
      // The old copy may hold the user's changes: keep it where it is instead of letting `finally` delete it.
      keepTemp = true
      throw new Error(`The new copy of ${input.name} is installed, but the old one could not be moved aside; it is still at ${old}: ${error instanceof Error ? error.message : String(error)}`)
    })
    return { status: "updated", name: input.name, changed, backup }
  } finally {
    if (!keepTemp) await fs.rm(temp, { recursive: true, force: true }).catch(() => {})
  }
}
