import { Config } from "@yukioshi/core/config"
import { Redact } from "@yukioshi/core/redact"
import { Config as ConfigSchema } from "@yukioshi/schema/config"
import { ShellSelect } from "@yukioshi/core/shell/select"
import { Effect, Schema } from "effect"
import { HttpServerResponse } from "effect/http"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"

export const ConfigHandler = HttpApiBuilder.group(Api, "server.config", (handlers) =>
  handlers
    .handle(
      "config.get",
      Effect.fnUntraced(function* () {
        const config = yield* Config.Service
        const entries = Schema.encodeUnknownSync(Schema.Array(ConfigSchema.Entry))(yield* config.entries())
        // Provider keys and other secrets stay on the server: the client sees placeholders, and PATCH cannot send them back.
        Redact.registerProviderCredentials(entries)
        return HttpServerResponse.jsonUnsafe(Redact.maskSecretSection(entries))
      }),
    )
    .handle(
      "config.update",
      Effect.fnUntraced(function* (ctx) {
        const config = yield* Config.Service
        if (!config.update) return yield* Effect.die(new Error("Config updates are unavailable"))
        return yield* config.update(ctx.payload).pipe(Effect.orDie)
      }),
    )
    .handle(
      "config.shells",
      Effect.fnUntraced(function* () {
        const shell = yield* ShellSelect.Service
        if (!shell.list) return yield* Effect.die(new Error("Shell discovery is unavailable"))
        return yield* shell.list()
      }),
    ),
)
