import * as SkillRecord from "@yukioshi/core/skill/record"

// The record logic lives in core (install writes it, remove and replace read it). These names stay for the CLI.
export const BASELINE = SkillRecord.BASELINE
export type Tree = SkillRecord.Tree
export const differences = SkillRecord.differences
export const readBaseline = SkillRecord.readBaseline

export function hashTree(dir: string) {
  return SkillRecord.hashTree(dir, SkillRecord.SKILL_OWN_FILES)
}

export function writeBaseline(dir: string) {
  return SkillRecord.writeBaseline(dir, SkillRecord.SKILL_OWN_FILES)
}
