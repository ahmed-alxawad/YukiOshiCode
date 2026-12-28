import { LSP } from "@yukioshi/core/lsp"
import { Effect } from "effect"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { response } from "../location"

export const LspHandler = HttpApiBuilder.group(Api, "server.lsp", (handlers) =>
  Effect.gen(function* () {
    return handlers.handle("lsp.status", () =>
      response(
        Effect.gen(function* () {
          const lsp = yield* LSP.Service
          return yield* lsp.status()
        }),
      ),
    )
  }),
)
