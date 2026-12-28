import { Provider } from "@yukioshi/core/provider"
import { Redact } from "@yukioshi/core/redact"
import { ProviderNotFoundError } from "@yukioshi/protocol/errors"
import { Effect } from "effect"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { response } from "../location"

export const ProviderHandler = HttpApiBuilder.group(Api, "server.provider", (handlers) =>
  Effect.gen(function* () {
    return handlers
      .handle(
        "provider.list",
        Effect.fnUntraced(function* () {
          const providers = yield* Provider.Service
          // Provider keys stay on the server: the client sees placeholders.
          return yield* response(providers.available().pipe(Effect.map((list) => Redact.maskProviderCredentials(list))))
        }),
      )
      .handle(
        "provider.get",
        Effect.fnUntraced(function* (ctx) {
          const providers = yield* Provider.Service
          const provider = yield* providers.get(ctx.params.providerID)
          if (!provider)
            return yield* new ProviderNotFoundError({
              providerID: ctx.params.providerID,
              message: `Provider not found: ${ctx.params.providerID}`,
            })
          return yield* response(Effect.succeed(Redact.maskProviderCredentials(provider)))
        }),
      )
  }),
)
