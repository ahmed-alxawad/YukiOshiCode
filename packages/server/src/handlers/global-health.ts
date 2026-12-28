import { Effect, Option } from "effect"
import { HttpRouter, HttpServerResponse } from "effect/http"
import { ServerAuth } from "../auth"
import { authorizedRequest, unauthorizedResponse } from "../middleware/authorization"

/** `GET /global/health`, which health checks and scripts written for earlier releases ask. Signed in like the API. */
export const layer = (version: string, password: Option.Option<string>, username = "yukioshi") => {
  const config: ServerAuth.Info = { username, password }
  return HttpRouter.add("GET", "/global/health", (request) =>
    Effect.gen(function* () {
      if (ServerAuth.required(config) && !(yield* authorizedRequest(request, config)))
        return unauthorizedResponse(request)
      return HttpServerResponse.jsonUnsafe({ healthy: true, version })
    }),
  )
}
