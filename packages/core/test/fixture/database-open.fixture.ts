import path from "path"
import { Effect, Layer } from "effect"
import { Database } from "@yukioshi/core/database/database"
import { Global } from "@yukioshi/util/global"

const file = process.argv[2]!

await Effect.runPromise(
  Effect.scoped(
    Effect.gen(function* () {
      const service = yield* Database.Service
      yield* service.db.run("SELECT 1")
    }).pipe(
      Effect.provide(
        Database.layer({ path: file }).pipe(Layer.provide(Global.layerWith({ data: path.dirname(file) }))),
      ),
    ),
  ),
)
