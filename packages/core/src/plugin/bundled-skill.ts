export * as BundledSkillPlugin from "./bundled-skill.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import path from "path"
import { Effect } from "effect"
import { fileURLToPath } from "url"
import { SkillFile } from "../config/plugin/skill-file.js"
import { SkillScan } from "../config/plugin/skill-scan.js"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Skill } from "../skill.js"

// The folder is read from disk in a source checkout. The release build embeds the same folder.
export const BUNDLED_SKILLS_DIR = fileURLToPath(new URL("../../skills", import.meta.url))

export const Plugin = define({
  id: "opencode.bundled-skill",
  effect: Effect.fn(function* () {
    const skills = yield* Skill.Service
    const bundled = yield* loadBundled(BUNDLED_SKILLS_DIR)
    yield* skills.transform((editor) => {
      for (const skill of bundled) editor.add(skill)
    })
  }),
})

// A skill that fails to parse is skipped with a debug log, as for user skills, so one bad file
// does not hide the rest of the bundle.
export const loadBundled = Effect.fn("BundledSkillPlugin.loadBundled")(function* (directory: string) {
  const fs = yield* FSUtil.Service
  const skills: Skill.Info[] = []
  for (const filepath of yield* SkillScan.scan(directory)) {
    // The scan also returns the folder's own notes (README, NOTICE), which are not skills.
    if (path.basename(filepath) !== "SKILL.md") continue
    const content = yield* fs.readFileStringSafe(filepath).pipe(Effect.orElseSucceed(() => undefined))
    if (!content) continue
    const parsed = SkillFile.parse(directory, filepath, content)
    if (parsed._tag === "Parsed") skills.push(parsed.skill)
  }
  return skills
})
