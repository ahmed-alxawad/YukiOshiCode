import { ApiUsageReport } from "@yukioshi/core/api-usage-report"
import { UsageLimits } from "@yukioshi/core/usage-limits"
import { ServiceUnavailableError } from "@yukioshi/protocol/errors"
import { Effect } from "effect"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { response } from "../location"

export const UsageHandler = HttpApiBuilder.group(Api, "server.usage", (handlers) =>
  Effect.gen(function* () {
    return handlers
      .handle(
        "usage.limits",
        Effect.fn("server.usage.limits")(function* () {
          const limits = yield* UsageLimits.Service
          return yield* response(
            limits.get().pipe(
              Effect.map((info) => info ?? null),
              Effect.mapError((error) => new ServiceUnavailableError({ message: error.message, service: "yukioshi" })),
            ),
          )
        }),
      )
      .handle(
        "usage.api",
        Effect.fn("server.usage.api")(function* () {
          const report = yield* ApiUsageReport.Service
          return yield* response(report.get())
        }),
      )
  }),
)
