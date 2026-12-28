// Ready-made scheduled tasks. A blueprint is data only: it creates no job, starts nothing and costs nothing until the
// user adds it on purpose. Each blueprint runs in manual permission mode (no --auto, no --review), so it asks nothing
// it was not given and refuses any action it could not approve.

import { presetToCron } from "./preset.js"

export interface Blueprint {
  readonly id: string
  readonly name: string
  readonly description: string
  /** A preset ("weekly mon 09:00") or a 5-field cron expression. */
  readonly schedule: string
  readonly prompt: string
}

export const BLUEPRINTS: readonly Blueprint[] = [
  {
    id: "weekly-dependency-review",
    name: "Weekly dependency review",
    description: "Every Monday morning, list outdated or vulnerable dependencies. Asks the model not to change files.",
    schedule: "weekly mon 09:00",
    prompt: "Check the dependencies for outdated or vulnerable packages and list what should be updated. Do not change any files.",
  },
  {
    id: "weekday-commit-summary",
    name: "Weekday commit summary",
    description: "Every weekday at 09:00, summarize the commits of the last working day. Asks the model not to change files.",
    schedule: "0 9 * * 1-5",
    prompt: "Summarize the commits from the last working day, grouped by area. Do not change any files.",
  },
  {
    id: "hourly-test-check",
    name: "Hourly test check",
    description: "Every hour, run the test suite and report failing tests. Asks the model not to change files.",
    schedule: "every 1h",
    prompt: "Run the test suite and report the failing tests with their likely cause. Do not change any files.",
  },
]

export function findBlueprint(id: string): Blueprint | undefined {
  return BLUEPRINTS.find((blueprint) => blueprint.id === id)
}

/** The 5-field cron expression a blueprint runs on. */
export function blueprintCron(blueprint: Blueprint): string {
  return presetToCron(blueprint.schedule) ?? blueprint.schedule
}
