// Settings of learned skills and learning nudges. Learned skills are loaded into every later session, so their
// switch is read from the global config only: a project config cannot turn them on.
export * as LearningSettings from "./settings.js"

import path from "node:path"
import type { Entry } from "@yukioshi/schema/config"
import { LearnedSkills } from "../skill/learned.js"

export const DEFAULT_MIN_TOOL_CALLS = 8
export const DEFAULT_EVERY_TURNS = 20

/** `learning.skills` from the global config documents only; off unless turned on there. */
export function skills(entries: readonly Entry[], globalConfigDirectory: string) {
  const root = path.resolve(globalConfigDirectory)
  const value = entries.reduce<unknown>((merged, entry) => {
    if (entry.type !== "document" || entry.path === undefined) return merged
    if (path.resolve(path.dirname(entry.path)) !== root || entry.info.learning?.skills === undefined) return merged
    return entry.info.learning.skills
  }, undefined)
  return LearnedSkills.settings(value as Parameters<typeof LearnedSkills.settings>[0])
}

/** Nudge settings from the global config documents only (a project cannot turn them on): the last one that sets each field wins. */
export function nudges(entries: readonly Entry[], globalConfigDirectory: string) {
  const root = path.resolve(globalConfigDirectory)
  return entries.reduce(
    (merged, entry) => {
      if (entry.type !== "document" || entry.path === undefined) return merged
      if (path.resolve(path.dirname(entry.path)) !== root || entry.info.learning === undefined) return merged
      const learning = entry.info.learning
      return {
        enabled: learning.nudges ?? merged.enabled,
        minToolCalls: learning.min_tool_calls ?? merged.minToolCalls,
        everyTurns: learning.every_turns ?? merged.everyTurns,
      }
    },
    {
      enabled: false,
      minToolCalls: DEFAULT_MIN_TOOL_CALLS,
      everyTurns: DEFAULT_EVERY_TURNS,
    } as { enabled: boolean; minToolCalls: number; everyTurns: number },
  )
}
