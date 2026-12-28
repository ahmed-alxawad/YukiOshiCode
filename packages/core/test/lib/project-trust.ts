import { InstructionTrust } from "@yukioshi/core/project/instruction-trust"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Location } from "@yukioshi/core/location"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"

/** Records the user's trust of a local folder in the given state directory, as `yukioshi trust` does. */
export const trustFolder = (directory: string, stateDir: string = Global.Path.state) =>
  Effect.promise(async () => {
    await ProjectTrust.grant(await ProjectTrust.canonical(directory), stateDir)
  })

/** Trusts the folder whose trust decides the instruction files of the test's Location, as the loaders check it. */
export const trustLocation = Effect.fnUntraced(function* () {
  const location = yield* Location.Service
  const global = yield* Global.Service
  yield* trustFolder(InstructionTrust.root(location), global.state)
})
