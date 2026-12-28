import { Indexing } from "@yukioshi/core/indexing/index"
import { Location } from "@yukioshi/core/location"
import { Effect } from "effect"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { response } from "../location"

export const IndexingHandler = HttpApiBuilder.group(Api, "server.indexing", (handlers) =>
  Effect.gen(function* () {
    return handlers.handle("indexing.status", () =>
      response(
        Effect.gen(function* () {
          const indexing = yield* Indexing.Service
          const location = yield* Location.Service
          return yield* indexing.status({ location })
        }),
      ),
    )
  }),
)
