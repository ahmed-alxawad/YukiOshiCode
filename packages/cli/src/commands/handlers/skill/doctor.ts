import { EOL } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { attempt } from "./location"
import { formatSkillCosts, scanSkills } from "../../../skill/doctor"

export default Runtime.handler(
  Commands.commands.skill.commands.doctor,
  Effect.fn("cli.skill.doctor")(function* () {
    const global = yield* Global.Service
    const top = yield* attempt(() => ProjectTrust.resolveRoot(process.cwd()))
    // The same folders `skill add` installs into, plus the project's own .yukioshi/skills folder.
    const folders = [
      path.join(global.config, "skills"),
      path.join(top, ".yukioshi", "skills"),
      path.join(top, ".opencode", "skills"),
    ]
    const costs = yield* attempt(() => scanSkills(folders))
    for (const line of formatSkillCosts(costs)) process.stdout.write(line + EOL)
  }),
)
