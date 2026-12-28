export * as SkillInstructions from "./instructions.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Context, Effect, Layer, Schema } from "effect"
import type { PermissionPolicy } from "../permission/policy.js"
import { Skill } from "../skill.js"
import { Instructions } from "../instructions/index.js"

const Summary = Schema.Struct({
  id: Skill.ID,
  name: Skill.Name,
  description: Schema.String,
})
type Summary = typeof Summary.Type

const entries = (skills: ReadonlyArray<Summary>) =>
  skills.flatMap((skill) => [
    "  <skill>",
    `    <id>${skill.id}</id>`,
    `    <name>${skill.name}</name>`,
    `    <description>${skill.description}</description>`,
    "  </skill>",
  ])

const render = (skills: ReadonlyArray<Summary>) =>
  [
    "Skills provide specialized instructions and workflows for specific tasks.",
    "Use the skill tool to load a skill when a task matches its description.",
    "The user may also invoke a skill directly. When that happens, its instructions appear in the conversation as a <skill_content> block, the same shape the skill tool returns. A skill that is already present this way does not need to be invoked again.",
    ...(skills.length === 0
      ? ["No skills are currently available."]
      : ["<available_skills>", ...entries(skills), "</available_skills>"]),
  ].join("\n")

const update = Instructions.listUpdate<Summary>({
  key: (skill) => skill.id,
  changed: (before, after) => before.name !== after.name || before.description !== after.description,
  entries,
  render,
  text: {
    replaced: "The available skills have changed. This list supersedes the previous available skills list.",
    added: "New skills are available in addition to those previously listed:",
    changed: "The following skills have changed. Each entry replaces the previously listed skill with the same ID:",
    removed: (ids) => `The following skill IDs are no longer available and must not be used: ${ids}.`,
  },
})

export interface Interface {
  /** Lists skills the given policy does not deny; callers pass the session's effective permission policy. */
  readonly load: (
    policy: PermissionPolicy.Policy,
    /** The selected agent's `skills`: their bodies are part of the instructions. */
    preload?: readonly string[],
  ) => Effect.Effect<Instructions.List>
}

// Most skills one agent can preload into its prompt.
const MAX_PRELOADED = 32

export class Service extends Context.Service<Service, Interface>()("@yukioshi/SkillInstructions") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const skills = yield* Skill.Service

    return Service.of({
      load: Effect.fn("SkillInstructions.load")(function* (policy, preload) {
        const allowed = Skill.available(yield* skills.list(), policy)
        const picked = [...new Set((preload ?? []).map((name) => name.trim()).filter((name) => name.length > 0))]
          .slice(0, MAX_PRELOADED)
          .flatMap((name) => allowed.find((skill) => skill.id === name || skill.name === name) ?? [])
        const preloaded = Instructions.make<string>({
          key: Instructions.Key.make("core/preloaded-skills"),
          codec: Schema.toCodecJson(Schema.String),
          read: Effect.forEach(picked, (skill) =>
            (skill.content ? Effect.succeed(skill.content) : skills.content(skill.id)).pipe(
              Effect.map(
                (content) => `<preloaded_skill name=${JSON.stringify(skill.name)}>\n${content.trim()}\n</preloaded_skill>`,
              ),
            ),
          ).pipe(
            Effect.map((blocks) => (blocks.length === 0 ? Instructions.removed : blocks.join("\n"))),
            Effect.orElseSucceed(() => Instructions.unavailable),
          ),
          render: {
            initial: (text) => text,
            changed: (_previous, current) => current,
            removed: () => "The preloaded skills no longer apply. Do not follow their instructions unless you load them.",
          },
        })
        const available = allowed
          .flatMap((skill) =>
            skill.description === undefined || skill.autoinvoke === false
              ? []
              : [{ id: skill.id, name: skill.name, description: skill.description }],
          )
          .toSorted((a, b) => a.id.localeCompare(b.id))
        const guidance = Instructions.make<ReadonlyArray<Summary>>({
          key: Instructions.Key.make("core/skill-guidance"),
          codec: Schema.toCodecJson(Schema.Array(Summary)),
          read: Effect.succeed(available.length === 0 ? Instructions.removed : available),
          render: {
            initial: render,
            changed: update,
            removed: () => "Skill guidance is no longer available. Do not use any previously listed skill.",
          },
        })
        return Instructions.combine([guidance, preloaded])
      }),
    })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [Skill.node] })
