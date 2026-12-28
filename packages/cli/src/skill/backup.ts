import { EOL } from "node:os"
import path from "node:path"
import type * as SkillRecord from "@yukioshi/core/skill/record"
import { oneLine } from "../support/terminal"

// Where the user's own changes go when an installed skill or plugin is removed or replaced. It sits in YukiOshi's
// data folder, never in a folder that is loaded as skills, commands or agents.
export function backupRoot(data: string) {
  return path.join(data, "backups")
}

// One line for the user: the name, the backup folder, and the files that were kept.
export function describeBackup(name: string, backup: SkillRecord.Backup) {
  return oneLine(`Kept your changes to ${name} in ${backup.path}: ${backup.files.join(", ")}`) + EOL
}
