export * as SkillSaveTool from "./skill-save.js"

import type { Context } from "@yukioshi/plugin/effect/plugin"
import { ToolFailure } from "@yukioshi/ai/effect"
import { Global } from "@yukioshi/util/global"
import { Effect, Schema } from "effect"
import path from "node:path"
import { Config } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"
import { LearningSettings } from "../../learning/settings.js"
import { Permission } from "../../permission.js"
import { MemoryScan } from "../../memory/scan.js"
import { Redact } from "../../redact.js"
import { RedactLog } from "../../redact-log.js"
import { Skill } from "../../skill.js"
import { LearnedSkills } from "../../skill/learned.js"

const DESCRIPTION = `Save a procedure you worked out as a skill you can load in later sessions, or remove one you saved.

Save a skill after finishing a task that needed a non-obvious, multi-step procedure you are likely to need again: a release process, a fix for a recurring build problem, a project-specific workflow. Write the steps so they can be followed without this conversation.

Do not save one-off facts, secrets, or anything the project's own docs already say. Saving with the name of an existing learned skill replaces it, so update a skill rather than adding a near-copy.`

export const Input = Schema.Struct({
  action: Schema.Literals(["save", "remove"]).annotate({ description: "save (create or replace) or remove" }),
  name: Schema.String.annotate({
    description: `Lowercase words joined by hyphens, at most ${LearnedSkills.NAME_MAX} characters, e.g. release-yukioshi`,
  }),
  description: Schema.optionalKey(Schema.String).annotate({
    description: `One sentence saying when to use the skill (at most ${LearnedSkills.DESCRIPTION_MAX} characters). Required for save.`,
  }),
  content: Schema.optionalKey(Schema.String).annotate({
    description: `The skill's instructions in Markdown (at most ${LearnedSkills.CONTENT_MAX} characters). Required for save.`,
  }),
})
export type Input = typeof Input.Type

export const Output = Schema.Struct({ name: Schema.String })
export type Output = typeof Output.Type

type Invocation = Parameters<typeof Permission.invocation>[0]

export const Plugin = {
  id: "opencode.tool.skill-save",
  effect: Effect.fn("SkillSaveTool.Plugin")(function* (ctx: Context) {
    const config = yield* Config.Service
    const global = yield* Global.Service
    const skills = yield* Skill.Service
    const permission = yield* Permission.Service
    const dir = LearnedSkills.root(global.data)

    // Registered only while learned skills are on in the global config; config changes reload the tool list.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), (entries) =>
      LearningSettings.skills(entries, global.config).enabled,
    )

    const save = Effect.fnUntraced(function* (input: Input, invocation: Invocation) {
      const entries = yield* config.entries()
      const options = RedactLog.settings(entries, global.config)
      const learn = LearningSettings.skills(entries, global.config)
      const name = input.name.trim()
      const fail = (content: string) => ({ output: { name }, content })

      if (!LearnedSkills.validName(name))
        return fail(`"${name}" is not a valid skill name. Use lowercase words joined by hyphens, e.g. fix-flaky-build.`)

      if (input.action === "remove") {
        yield* permission.assert({
          action: "skill_save",
          resources: [name],
          save: [name],
          metadata: { action: input.action, name },
          ...Permission.invocation(invocation),
        })
        const removed = yield* Effect.promise(() => LearnedSkills.remove(dir, name))
        return {
          output: { name },
          content: removed
            ? `Moved ${name} to the archive. It is no longer listed from the next session.`
            : `There is no learned skill named ${name}. Only skills you saved with skill_save can be removed.`,
        }
      }

      const description = Redact.mask((input.description ?? "").replace(/\s+/g, " ").trim(), options)
      const content = Redact.mask((input.content ?? "").trim(), options)
      if (!description || !content) return fail("Both description and content are needed to save a skill.")
      if (description.length > LearnedSkills.DESCRIPTION_MAX)
        return fail(`The description is ${description.length} characters; keep it to ${LearnedSkills.DESCRIPTION_MAX}.`)
      if (content.length > LearnedSkills.CONTENT_MAX)
        return fail(`The content is ${content.length} characters; keep it to ${LearnedSkills.CONTENT_MAX}.`)
      // A learned skill is loaded as instructions later, so text that gives new instructions is refused here.
      const scan = MemoryScan.check(`${description}\n${content}`)
      if (scan.level === "refuse") return fail(`Not saved: ${scan.reasons.join("; ")}. Save only the procedure itself.`)

      // Never shadow a bundled, project, or user skill: a learned skill gets a name of its own.
      const taken = yield* skills.get(Skill.ID.make(name))
      if (taken && !taken.path.startsWith(dir + path.sep))
        return fail(`A skill named ${name} already exists (${taken.path}). Choose a different name.`)

      // The approval shows the whole skill, so the user can read what is saved before saying yes.
      yield* permission.assert({
        action: "skill_save",
        resources: [name],
        save: [name],
        metadata: { action: input.action, name, description, content },
        ...Permission.invocation(invocation),
      })
      const result = yield* Effect.promise(() =>
        LearnedSkills.save(dir, { name, description, content, max: learn.max, staleDays: learn.staleDays }),
      )
      if (result.status === "similar")
        return fail(
          `A learned skill with a similar purpose exists: ${result.similar}. Load it, and save under the name ${result.similar} to update it instead of adding a near-copy.`,
        )
      return {
        output: { name },
        content: [
          `${result.status === "updated" ? "Updated" : "Saved"} the skill ${name}. It is listed from the next session.`,
          ...(result.retired.length > 0 ? [`Retired to keep the set small: ${result.retired.join(", ")}.`] : []),
        ].join("\n"),
      }
    })

    yield* ctx.tool
      .transform((editor) => {
        if (!LearningSettings.skills(loaded.entries, global.config).enabled) return
        editor.add({
          name: "skill_save",
          description: DESCRIPTION,
          input: Input,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            save(input, context).pipe(
              Effect.mapError((error) => new ToolFailure({ message: `Unable to save skill: ${String(error)}`, error })),
            ),
        })
      })
      .pipe(Effect.orDie)
  }),
}
