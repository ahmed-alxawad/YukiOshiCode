import { oneLine } from "../../../support/terminal"
import { EOL } from "node:os"
import fs from "node:fs/promises"
import path from "node:path"
import { Effect } from "effect"
import { LearnedSkills } from "@yukioshi/core/skill/learned"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { attempt } from "./location"
import { journeyLines, retiredNames } from "../../../skill/journey"

export default Runtime.handler(
  Commands.commands.skill.commands.journey,
  Effect.fn("cli.skill.journey")(function* () {
    const global = yield* Global.Service
    const dir = LearnedSkills.root(global.data)
    const index = yield* attempt(() => LearnedSkills.readIndex(dir))
    const archived = yield* attempt(() => fs.readdir(path.join(dir, ".archive")).catch(() => [] as string[]))
    for (const line of journeyLines(index, retiredNames(archived))) process.stdout.write(oneLine(line) + EOL)
  }),
)
